//! The directory card: the one view of an employee (`who`) that several slices print —
//! `person inspect` and `team inspect` (organization), `agent inspect` (hiring) and
//! `directory list` / `who` (organization). Its rendering lives here once, so the slices share
//! the view without naming each other; its declarative schema lives in
//! `org_command_catalogue::shared`.

use org_command::{Answer, Refusal, Request};
use org_proto::directory::{DirectoryCard, MemberPresence, WhoResult};
use org_proto::org::MemberKind;
use org_proto::ErrorCode;
use serde_json::{json, Map, Value};

use crate::runtime::input::{decode_err, require_str};
use crate::runtime::transport::OfficeTransport;

/// The card as a command prints it; each row's schema keeps the fields it declares.
pub(crate) fn card_value(card: &DirectoryCard) -> Value {
    let teams: Vec<Value> = card
        .teams
        .iter()
        .map(|t| {
            let mut map = Map::new();
            map.insert("id".into(), json!(t.id));
            map.insert("name".into(), json!(t.name));
            if let Some(title) = &t.title_in_team {
                map.insert("title_in_team".into(), json!(title));
            }
            Value::Object(map)
        })
        .collect();
    let mut map = Map::new();
    map.insert("id".into(), json!(card.id));
    map.insert("name".into(), json!(card.name));
    if let Some(handle) = &card.handle {
        map.insert("handle".into(), json!(handle));
    }
    map.insert("kind".into(), json!(card.kind));
    map.insert("owner".into(), json!(card.owner));
    if let Some(status) = card.agent_status {
        map.insert("agent_status".into(), json!(status));
    }
    if let Some(title) = &card.role_title {
        map.insert("role_title".into(), json!(title));
    }
    map.insert("presence".into(), json!(card.presence));
    if let Some(mode) = card.session_mode {
        map.insert("session_mode".into(), json!(mode));
    }
    if let Some(external) = &card.external_session {
        map.insert("external_session".into(), json!(external));
    }
    map.insert("revision".into(), json!(card.revision));
    map.insert("teams".into(), Value::Array(teams));
    Value::Object(map)
}

/// Every card `who` answers for `params`.
pub(crate) fn who<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    params: Value,
) -> Result<Vec<DirectoryCard>, Refusal> {
    let raw = transport.call_method("who", params)?;
    let who: WhoResult = serde_json::from_value(raw).map_err(|_| decode_err("who"))?;
    Ok(who.members)
}

/// Actionable operator recovery command for an agent held in `recovery_required`.
pub(crate) fn recovery_next_action(member_ref: &str) -> String {
    format!("Run `agentic-org agent clear-stall --member {member_ref}` to clear the recovery hold.")
}

/// Whether a `member.session_inspect` payload reports an agent held in `recovery_required`.
pub(crate) fn is_recovery_required(session_inspect: &Value) -> bool {
    session_inspect
        .get("session")
        .and_then(|session| session.get("recovery_required"))
        .and_then(Value::as_bool)
        == Some(true)
        || session_inspect
            .get("blocker")
            .and_then(|blocker| blocker.get("kind"))
            .and_then(Value::as_str)
            == Some("recovery_required")
}

/// Resolves an agent `@handle`, handle, or employee UUIDv7 to its canonical employee UUIDv7.
pub(crate) fn resolve_agent_id<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    member: &str,
) -> Result<String, Refusal> {
    let trimmed = member.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(Refusal::new(
            ErrorCode::InvalidRequest,
            "Missing or invalid agent reference for --member.",
            "Pass an agent @handle or employee UUIDv7 to --member.",
        ));
    }
    if org_proto::is_uuid_v7(trimmed) {
        return Ok(trimmed.to_owned());
    }
    let cards = who(transport, json!({ "member": trimmed }))?;
    if let Some(card) = cards.iter().find(|c| c.kind == MemberKind::Agent) {
        return Ok(card.id.clone());
    }
    if !cards.is_empty() {
        return Err(Refusal::new(
            ErrorCode::InvalidRequest,
            "Target employee is not an agent.",
            "Pass an agent @handle or employee UUIDv7 to --member.",
        ));
    }
    Err(Refusal::new(
        ErrorCode::NotFound,
        "No active agent matches that reference.",
        "Run `org inspect` to see active members.",
    ))
}

/// Answers `person inspect` or `agent inspect` (`resource`): the card of `--member`, refused when
/// it names no active employee of that kind.
pub(crate) fn inspect_member<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    request: &Request,
    resource: &str,
) -> Result<Answer, Refusal> {
    let member = require_str(request, "member")?;
    let cards = who(transport, json!({ "member": member }))?;
    let expected = if resource == "person" {
        MemberKind::Person
    } else {
        MemberKind::Agent
    };
    let Some(card) = cards.iter().find(|c| c.kind == expected) else {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            format!("No active {resource} matches that reference."),
            "Run `org inspect` to see active members.",
        ));
    };
    let mut value = card_value(card);
    if expected == MemberKind::Agent && card.presence == MemberPresence::UnableToRun {
        if let Ok(inspect) =
            transport.call_method("member.session_inspect", json!({ "employee_id": card.id }))
        {
            if is_recovery_required(&inspect) {
                let target = card
                    .handle
                    .as_deref()
                    .map(|handle| format!("@{handle}"))
                    .unwrap_or_else(|| card.id.clone());
                if let Value::Object(ref mut map) = value {
                    map.insert("next_action".into(), json!(recovery_next_action(&target)));
                }
            }
        }
    }
    Ok(Answer::completed(value))
}
