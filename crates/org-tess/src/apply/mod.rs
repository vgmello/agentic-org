//! Two-phase human-authenticated HostChannel `suggestion.apply` execution (`TASK-80.4` Part B,
//! `TASK-254`).
//!
//! Security boundary:
//! - Strictly `via_grant: true` (verified human HostChannel grant ONLY — never Tess or any agent).
//! - Verifies `suggestion.for_caller_id == caller_id` (fails closed with `NotFound` for any other
//!   caller — zero existence oracle).
//! - Reserves `applying: true` atomically under the suggestion mutex (with a panic-safe RAII
//!   guard) and drops the mutex before re-running live preflight, `expected_revision` CAS, and
//!   direct typed RPC translation under the human caller's own `via_grant: true` authority.
//! - Transitions to `SuggestionStatus::Applied` atomically (single-use; replay returns `Conflict`).

use org_command_catalogue::{Command, IfMatch};
use org_proto::tess::{
    SuggestionApplyParams, SuggestionApplyReceipt, SuggestionApplyResult, SuggestionAttribution,
    SuggestionView,
};
use org_proto::{format_rfc3339_ms, ApiError, ErrorCode, Outcome, Request};
use serde_json::Value;

use crate::ports::ApplyExecFn;
use crate::preflight::{preflight_target, resolve_target_command, PreflightContext};
use crate::translate::{prepare_apply_rpc, shape_output, unreadable};
use crate::{unavailable, CallerContext, TessService};

/// Maximum RPC sub-calls permitted while executing a single applied proposal.
const MAX_APPLY_SUBCALLS: usize = 8;

/// Read-only lookup RPCs permitted while executing an allowlisted write proposal (never any write,
/// auth, provider, session, or Tess method).
const APPLY_HELPER_READ_CALLS: &[&str] = &[
    "chat.channels",
    "chat.conversations",
    "docs.inspect",
    "docs.list",
    "hr.hire.inspect",
    "hr.hire.list",
    "msg.get",
    "operation.get",
    "org.snapshot",
    "process.show",
    "project.inspect",
    "project.list",
    "repo.list",
    "role.inspect",
    "role.list",
    "tasks.inspect",
    "tasks.list",
    "who",
    "worktree.list",
];

struct ApplyInFlightGuard<'a> {
    svc: &'a TessService,
    suggestion_id: String,
    caller_id: String,
    armed: bool,
}

impl<'a> ApplyInFlightGuard<'a> {
    fn new(svc: &'a TessService, suggestion_id: String, caller_id: String) -> Self {
        Self {
            svc,
            suggestion_id,
            caller_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ApplyInFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut store = self
            .svc
            .suggestions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.release_applying(&self.suggestion_id, &self.caller_id);
    }
}

pub(crate) fn is_permitted_apply_call(
    method: &str,
    allowed_write_a: &str,
    allowed_write_b: &str,
) -> bool {
    if method.starts_with("suggestion.")
        || method.starts_with("tess.")
        || method.starts_with("auth.")
        || method.starts_with("provider.")
        || method.starts_with("member.session_")
        || method.starts_with("member.external_")
        || method == "git.push"
        || method == "office.remove"
        || method == "office.restart"
    {
        return false;
    }
    method == allowed_write_a
        || method == allowed_write_b
        || APPLY_HELPER_READ_CALLS.contains(&method)
}

/// Checked RPC executor enforcing [`is_permitted_apply_call`] and [`MAX_APPLY_SUBCALLS`] before
/// forwarding any wire request to the office server as `caller_id`.
struct ApplyExecContext<'a> {
    caller_id: &'a str,
    allowed_write_a: &'a str,
    allowed_write_b: &'a str,
    exec: &'a ApplyExecFn<'a>,
    subcalls: usize,
}

impl<'a> ApplyExecContext<'a> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, ApiError> {
        if !is_permitted_apply_call(method, self.allowed_write_a, self.allowed_write_b) {
            return Err(ApiError::new(
                ErrorCode::NotAuthorized,
                format!("proposal apply cannot invoke `{method}`"),
            ));
        }
        if self.subcalls >= MAX_APPLY_SUBCALLS {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "proposal apply exceeded maximum sub-call limit",
            ));
        }
        self.subcalls += 1;
        let request = Request {
            id: self.subcalls as u64,
            method: method.to_owned(),
            params,
            principal: None,
        };
        let response = (self.exec)(self.caller_id, &request);
        match response.outcome {
            Outcome::Result(val) => Ok(val),
            Outcome::Error(err) => Err(err),
        }
    }
}

pub(crate) fn handle_apply(
    svc: &TessService,
    context: &CallerContext,
    via_grant: bool,
    apply_exec: Option<&ApplyExecFn<'_>>,
    params: SuggestionApplyParams,
) -> Result<SuggestionApplyResult, ApiError> {
    if !via_grant {
        return Err(ApiError::new(
            ErrorCode::NotAuthorized,
            "applying suggestions requires a verified human HostChannel grant",
        ));
    }
    let CallerContext::HumanCaller { caller_id, .. } = context else {
        return Err(ApiError::new(
            ErrorCode::NotAuthorized,
            "only the addressed human caller may apply a suggestion",
        ));
    };
    let exec = apply_exec.ok_or_else(|| {
        ApiError::new(
            ErrorCode::Unavailable,
            "proposal apply execution is unavailable on this office",
        )
    })?;
    let caller_revision =
        parse_caller_revision(params.expected_revision, params.if_match.as_deref())?;

    let now_ms = svc.now_ms();
    let reserved = {
        let mut store = svc.suggestions.lock().unwrap_or_else(|p| p.into_inner());
        store.reserve_for_apply(&params.suggestion_id, caller_id, now_ms)?
    };
    let mut guard = ApplyInFlightGuard::new(svc, reserved.id.clone(), caller_id.clone());

    let effective_revision = reconcile_revision(reserved.expected_revision, caller_revision)?;
    let live_authority = svc.office().caller_authority(caller_id).map_err(|e| {
        unavailable(
            "tess_calls.apply_authority",
            &e,
            "unable to verify caller authority",
        )
    })?;
    if !(live_authority.active && live_authority.is_person) {
        return Err(ApiError::new(
            ErrorCode::NotAuthorized,
            "caller is no longer an active person",
        ));
    }

    let row = resolve_target_command(&reserved.command)?;
    let preflight_ctx = PreflightContext {
        tess_id: &reserved.created_by_member_id,
        caller_id,
        authority: &live_authority,
    };
    let preflight = preflight_target(
        svc,
        &preflight_ctx,
        row,
        &reserved.input,
        effective_revision,
    )?;

    let applied_result = execute_command_as_human(
        svc,
        caller_id,
        row,
        &preflight.call,
        &reserved,
        effective_revision,
        exec,
    )?;

    let applied_at =
        format_rfc3339_ms(svc.now_ms()).unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into());
    let updated_view = {
        let mut store = svc.suggestions.lock().unwrap_or_else(|p| p.into_inner());
        let view = store.complete_apply(&reserved.id, caller_id, applied_at.clone())?;
        guard.disarm();
        view
    };

    let attribution = SuggestionAttribution {
        actor_member_id: caller_id.clone(),
        proposed_by_member_id: updated_view.created_by_member_id.clone(),
    };
    let receipt = build_receipt(&updated_view, &applied_result, applied_at);

    Ok(SuggestionApplyResult {
        suggestion: updated_view,
        applied_result,
        attribution,
        receipt,
    })
}

pub(crate) fn parse_caller_revision(
    expected_revision: Option<u64>,
    if_match: Option<&str>,
) -> Result<Option<u64>, ApiError> {
    let parsed_if_match = match if_match {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            let digits = trimmed
                .strip_prefix("rev-")
                .or_else(|| trimmed.strip_prefix('v'))
                .unwrap_or(trimmed);
            let rev = digits.parse::<u64>().map_err(|_| {
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "`if_match` must be a non-negative integer revision",
                )
            })?;
            Some(rev)
        }
    };
    if let (Some(a), Some(b)) = (expected_revision, parsed_if_match) {
        if a != b {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "`expected_revision` and `if_match` disagree",
            ));
        }
    }
    Ok(expected_revision.or(parsed_if_match))
}

pub(crate) fn reconcile_revision(
    stored: Option<u64>,
    caller: Option<u64>,
) -> Result<Option<u64>, ApiError> {
    if let (Some(stored_rev), Some(caller_rev)) = (stored, caller) {
        if stored_rev != caller_rev {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                format!(
                    "proposal pinned revision {stored_rev}, which does not match caller revision {caller_rev}"
                ),
            ));
        }
    }
    Ok(stored.or(caller))
}

fn execute_command_as_human(
    svc: &TessService,
    caller_id: &str,
    row: &'static Command,
    preflight_call: &str,
    suggestion: &SuggestionView,
    effective_revision: Option<u64>,
    exec: &ApplyExecFn<'_>,
) -> Result<Value, ApiError> {
    let rev = (row.if_match() != IfMatch::No)
        .then_some(effective_revision)
        .flatten();
    let mut next_id = || svc.next_uuid_v7();
    let prepared = prepare_apply_rpc(&mut next_id, row.resource, row.verb, &suggestion.input, rev)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Unsupported,
                format!("proposal apply does not support `{}`", row.name()),
            )
        })??;

    let mut ctx = ApplyExecContext {
        caller_id,
        allowed_write_a: preflight_call,
        allowed_write_b: row.call,
        exec,
        subcalls: 0,
    };
    let mut prepared = prepared;
    resolve_apply_refs(svc, caller_id, prepared.method, &mut prepared.params)?;
    if matches!(prepared.method, "docs.update" | "docs.move" | "docs.delete") {
        if let Some(obj) = prepared.params.as_object_mut() {
            let doc_ref = obj
                .get("document_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let project = obj
                .get("project")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !doc_ref.is_empty() && !org_proto::is_uuid_v7(&doc_ref) {
                let inspected = ctx.call(
                    "docs.inspect",
                    serde_json::json!({ "project": project, "document": doc_ref }),
                )?;
                let resolved = inspected
                    .get("document")
                    .and_then(|d| d.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| unreadable("docs.inspect"))?
                    .to_owned();
                obj.insert("document_id".into(), Value::String(resolved));
            }
        }
    }
    let raw = ctx.call(prepared.method, prepared.params)?;
    shape_output(prepared.method, prepared.shape, raw)
}

fn resolve_team_param(
    svc: &TessService,
    snap: &org_proto::org::OrgSnapshot,
    obj: &mut serde_json::Map<String, Value>,
    field: &str,
    allow_unique_name: bool,
) -> Result<(), ApiError> {
    let Some(raw) = obj
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !org_proto::is_uuid_v7(s))
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let resolved = match crate::preflight::resolve_active_team(svc, snap, &raw)? {
        Some(team) => team.id.clone(),
        None if allow_unique_name => {
            let matches: Vec<&str> = snap
                .teams
                .iter()
                .filter(|t| t.name == raw)
                .map(|t| t.id.as_str())
                .collect();
            if matches.len() == 1 {
                matches[0].to_owned()
            } else {
                return Err(ApiError::new(
                    ErrorCode::NotFound,
                    format!("target team `{raw}` not found"),
                ));
            }
        }
        None => {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                format!("target team `{raw}` not found"),
            ));
        }
    };
    obj.insert(field.into(), Value::String(resolved));
    Ok(())
}

fn resolve_member_param(
    snap: &org_proto::org::OrgSnapshot,
    caller_id: &str,
    obj: &mut serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), ApiError> {
    let Some(raw) = obj
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !org_proto::is_uuid_v7(s))
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let resolved = crate::preflight::resolve_member_id(snap, caller_id, &raw).ok_or_else(|| {
        ApiError::new(
            ErrorCode::NotFound,
            format!("target member `{raw}` not found"),
        )
    })?;
    obj.insert(field.into(), Value::String(resolved));
    Ok(())
}

fn resolve_project_param(
    svc: &TessService,
    obj: &mut serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), ApiError> {
    let Some(raw) = obj
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !org_proto::is_uuid_v7(s))
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let project = svc.office().inspect_project(&raw).map_err(|e| {
        unavailable(
            "tess_calls.inspect_project",
            &e,
            "unable to resolve target project",
        )
    })??;
    obj.insert(field.into(), Value::String(project.id));
    Ok(())
}

/// Resolves human-friendly team/member/project refs accepted by preflight into canonical UUIDv7s
/// before dispatching to UUIDv7-only RPC handlers (`TASK-221`).
fn resolve_apply_refs(
    svc: &TessService,
    caller_id: &str,
    method: &str,
    params: &mut Value,
) -> Result<(), ApiError> {
    let Some(obj) = params.as_object_mut() else {
        return Ok(());
    };
    let needs_snap = matches!(
        method,
        "team.set_max_members"
            | "member.agent_update"
            | "member.agent_move"
            | "member.agent_set_status"
            | "member.agent_offboard"
            | "tasks.create"
            | "tasks.assign"
    );
    if !needs_snap {
        return Ok(());
    }
    let snap = svc.office().org_snapshot().map_err(|e| {
        unavailable(
            "tess_calls.org_snapshot",
            &e,
            "unable to inspect organization",
        )
    })?;
    match method {
        "team.set_max_members" => resolve_team_param(svc, &snap, obj, "team_id", false)?,
        "member.agent_update" => {
            resolve_member_param(&snap, caller_id, obj, "member_id")?;
            resolve_member_param(&snap, caller_id, obj, "reports_to_member_id")?;
        }
        "member.agent_move" => {
            resolve_member_param(&snap, caller_id, obj, "member_id")?;
            resolve_team_param(svc, &snap, obj, "to_team_id", false)?;
        }
        "member.agent_set_status" | "member.agent_offboard" => {
            resolve_member_param(&snap, caller_id, obj, "member_id")?;
        }
        "tasks.create" => {
            resolve_team_param(svc, &snap, obj, "team_id", true)?;
            resolve_team_param(svc, &snap, obj, "assigned_team_id", false)?;
            resolve_member_param(&snap, caller_id, obj, "assignee_id")?;
            resolve_project_param(svc, obj, "project_id")?;
        }
        "tasks.assign" => {
            resolve_team_param(svc, &snap, obj, "assigned_team_id", false)?;
            resolve_member_param(&snap, caller_id, obj, "assignee_id")?;
        }
        _ => {}
    }
    Ok(())
}

fn build_receipt(
    suggestion: &SuggestionView,
    applied_result: &Value,
    applied_at: String,
) -> SuggestionApplyReceipt {
    let (entity_href, entity_label) = extract_entity_link(&suggestion.call, applied_result);
    SuggestionApplyReceipt {
        summary: suggestion.summary.clone(),
        entity_href,
        entity_label,
        applied_at,
    }
}

fn field_str(data: &Value, key: &str) -> Option<String> {
    data.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn nested_field_str(data: &Value, parent: &str, key: &str) -> Option<String> {
    data.get(parent)
        .and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_task_link(data: &Value) -> Option<(String, String)> {
    let key = field_str(data, "key")?;
    let label = field_str(data, "title").unwrap_or_else(|| key.clone());
    Some((format!("/work/{key}"), label))
}

fn extract_project_link(call: &str, data: &Value) -> Option<(String, String)> {
    let allow_bare_id = !matches!(call, "project.add_team" | "project.remove_team");
    let id = field_str(data, "project_id")
        .or_else(|| allow_bare_id.then(|| field_str(data, "id")).flatten())?;
    let label = field_str(data, "name")
        .or_else(|| field_str(data, "key"))
        .unwrap_or_else(|| id.clone());
    Some((format!("/projects/{id}"), label))
}

fn extract_process_link(data: &Value) -> Option<(String, String)> {
    let id = field_str(data, "document_id")
        .or_else(|| nested_field_str(data, "document", "id"))
        .or_else(|| field_str(data, "id"))?;
    let label = nested_field_str(data, "document", "title")
        .or_else(|| field_str(data, "title"))
        .unwrap_or_else(|| id.clone());
    Some((format!("/settings/processes/documents/{id}"), label))
}

fn extract_id_link(
    data: &Value,
    primary_key: &str,
    fallback_key: &str,
    label_key: &str,
    prefix: &str,
) -> Option<(String, String)> {
    let id = field_str(data, primary_key).or_else(|| field_str(data, fallback_key))?;
    let label = field_str(data, label_key).unwrap_or_else(|| id.clone());
    Some((format!("{prefix}{id}"), label))
}

fn extract_org_entity_link(call: &str, data: &Value) -> Option<(String, String)> {
    if matches!(
        call,
        "team.delete" | "member.remove" | "member.agent_offboard" | "member.offboard"
    ) {
        return None;
    }
    match call.split('.').next().unwrap_or("") {
        "project" => extract_project_link(call, data),
        "team" if call == "team.set_title" => {
            extract_id_link(data, "member_id", "id", "name", "/members/")
        }
        "team" => extract_id_link(data, "team_id", "id", "name", "/teams/"),
        "member" => extract_id_link(data, "member_id", "id", "name", "/members/"),
        "role" => extract_id_link(data, "role_id", "id", "name", "/settings/roles/"),
        _ => None,
    }
}

fn extract_work_or_chat_link(call: &str, data: &Value) -> Option<(String, String)> {
    if call.starts_with("tasks.") {
        return extract_task_link(data);
    }
    if call.starts_with("process.") {
        return extract_process_link(data);
    }
    if call.starts_with("chat.channel_") {
        return extract_id_link(data, "id", "conversation_id", "name", "/chat?c=");
    }
    if call.starts_with("hr.hire") {
        let id = field_str(data, "request_id").or_else(|| field_str(data, "id"))?;
        return Some(("/teams/hires".to_owned(), format!("Hire {id}")));
    }
    None
}

pub(crate) fn extract_entity_link(call: &str, data: &Value) -> (Option<String>, Option<String>) {
    match extract_work_or_chat_link(call, data).or_else(|| extract_org_entity_link(call, data)) {
        Some((href, label)) => (Some(href), Some(label)),
        None => (None, None),
    }
}
