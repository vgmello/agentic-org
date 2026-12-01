//! Automatic channels and addressable-employee resolution: the virtual `#general`, team and
//! project channels synthesized from the organization snapshot, their effective members,
//! channel-name slugs, and employee addressability.
//!
//! Lives outside `messaging::features` so `messaging::access` and sibling facades never form a
//! module cycle with `messaging::features`.

use std::collections::BTreeSet;

use org_proto::chat::{AutoScope, ConversationKind};
use org_proto::{ApiError, ErrorCode};
use org_store::Id;

use crate::messaging::{
    ports::MessagingRead,
    records::{self, ConversationRecord, SCHEMA_VERSION},
};
use crate::organization::records::{Employee, EmployeeStatus, TeamStatus};
use crate::projects::records::Project;

pub(crate) const MAX_CHANNEL_NAME_LEN: usize = 64;

/// Whether `emp` can participate in or be addressed by messaging (`Active` or `Paused`).
pub(crate) fn is_addressable_employee(emp: &Employee) -> bool {
    matches!(emp.status, EmployeeStatus::Active | EmployeeStatus::Paused)
}

/// Resolves a messaging recipient reference (`"owner"`, employee UUIDv7, `@handle`,
/// bare handle, or display name).
pub(crate) fn resolve_employee<'a>(
    employees: &'a [Employee],
    owner: &Id,
    reference: &str,
) -> Result<&'a Employee, ApiError> {
    let trimmed = reference.trim();
    if let Some(handle) = trimmed.strip_prefix('@') {
        let key = handle.to_lowercase();
        let mut matches = employees
            .iter()
            .filter(|employee| !key.is_empty() && employee.handle.to_lowercase() == key);
        return match (matches.next(), matches.next()) {
            (Some(employee), None) => Ok(employee),
            (None, _) => Err(ApiError::new(
                ErrorCode::UnknownRecipient,
                "unknown recipient handle",
            )),
            (_, Some(_)) => Err(ApiError::new(
                ErrorCode::StorageError,
                "recipient handle is not unique",
            )),
        };
    }
    if trimmed.eq_ignore_ascii_case("office") {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "the office cannot be addressed here",
        ));
    }
    if trimmed.eq_ignore_ascii_case("owner") {
        return employees
            .iter()
            .find(|e| e.id == *owner && is_addressable_employee(e))
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "owner not found"));
    }
    if let Some(by_id) = employees.iter().find(|e| e.id.as_str() == trimmed) {
        return Ok(by_id);
    }
    let key = trimmed.to_lowercase();
    employees
        .iter()
        .find(|e| e.handle.to_lowercase() == key || e.name.trim().to_lowercase() == key)
        .ok_or_else(|| ApiError::new(ErrorCode::UnknownRecipient, "unknown recipient"))
}

/// Synthesizes missing automatic channels (`#general`, team channels, project channels)
/// deterministically from the current organization snapshot. Membership is resolved dynamically
/// via [`effective_auto_members`] so persisted auto-channel records stay compact at any org size
/// (`TASK-52` P12-#2).
pub fn virtual_auto_channels(
    read: &impl MessagingRead,
    now_utc: &str,
) -> Result<Vec<ConversationRecord>, org_store::EngineError> {
    let existing = read.conversation_catalog(false)?;
    virtual_channels_missing_from(read, &existing, now_utc).map(|(channels, _)| channels)
}

fn virtual_channels_missing_from(
    read: &impl MessagingRead,
    existing: &[ConversationRecord],
    now_utc: &str,
) -> Result<(Vec<ConversationRecord>, Vec<Project>), org_store::EngineError> {
    let Some(org) = read.organization()? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut out = Vec::new();
    if !existing
        .iter()
        .any(|c| c.auto_scope == Some(AutoScope::Organization))
    {
        out.push(ConversationRecord {
            schema_version: SCHEMA_VERSION,
            revision: 1,
            organization_id: org.id.clone(),
            id: records::derive_conversation_id("auto:org", org.id.as_str()),
            kind: ConversationKind::Channel,
            name: Some("general".into()),
            auto_scope: Some(AutoScope::Organization),
            team_id: None,
            project_id: None,
            archived: false,
            created_at: now_utc.to_owned(),
            memberships: Vec::new(),
            pins: Vec::new(),
        });
    }
    out.extend(virtual_team_channels(read, &org.id, existing, now_utc)?);
    let projects = read.projects()?;
    out.extend(virtual_project_channels(
        &projects, &org.id, existing, now_utc,
    ));
    Ok((out, projects))
}

fn virtual_team_channels(
    read: &impl MessagingRead,
    org_id: &Id,
    existing: &[ConversationRecord],
    now_utc: &str,
) -> Result<Vec<ConversationRecord>, org_store::EngineError> {
    let mut out = Vec::new();
    for team in read.teams()? {
        if team.status != TeamStatus::Active {
            continue;
        }
        let exists = existing
            .iter()
            .any(|c| c.auto_scope == Some(AutoScope::Team) && c.team_id.as_ref() == Some(&team.id));
        if exists {
            continue;
        }
        out.push(ConversationRecord {
            schema_version: SCHEMA_VERSION,
            revision: 1,
            organization_id: org_id.clone(),
            id: records::derive_conversation_id("auto:team", team.id.as_str()),
            kind: ConversationKind::Channel,
            name: Some(slugify_channel(&team.name)),
            auto_scope: Some(AutoScope::Team),
            team_id: Some(team.id),
            project_id: None,
            archived: false,
            created_at: now_utc.to_owned(),
            memberships: Vec::new(),
            pins: Vec::new(),
        });
    }
    Ok(out)
}

fn virtual_project_channels(
    projects: &[Project],
    org_id: &Id,
    existing: &[ConversationRecord],
    now_utc: &str,
) -> Vec<ConversationRecord> {
    let mut out = Vec::new();
    for project in projects {
        if project.archived {
            continue;
        }
        let exists = existing.iter().any(|c| {
            c.auto_scope == Some(AutoScope::Project) && c.project_id.as_ref() == Some(&project.id)
        });
        if exists {
            continue;
        }
        out.push(ConversationRecord {
            schema_version: SCHEMA_VERSION,
            revision: 1,
            organization_id: org_id.clone(),
            id: records::derive_conversation_id("auto:project", project.id.as_str()),
            kind: ConversationKind::Channel,
            name: Some(project.slug.clone()),
            auto_scope: Some(AutoScope::Project),
            team_id: None,
            project_id: Some(project.id.clone()),
            archived: false,
            created_at: now_utc.to_owned(),
            memberships: Vec::new(),
            pins: Vec::new(),
        });
    }
    out
}

pub(crate) fn slugify_channel(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "channel".into()
    } else {
        trimmed.chars().take(MAX_CHANNEL_NAME_LEN).collect()
    }
}

pub(crate) fn active_member(conv: &ConversationRecord, employee_id: &Id) -> bool {
    conv.memberships
        .iter()
        .any(|m| m.employee_id == *employee_id && m.left_at.is_none())
}

pub(crate) fn effective_auto_members(
    read: &impl MessagingRead,
    conv: &ConversationRecord,
    owner: &Id,
) -> Result<Vec<Id>, org_store::EngineError> {
    let owner = crate::organization::owner::effective_owner_id(read, owner)?;
    let employees = read.employees()?;
    let active: Vec<&Employee> = employees
        .iter()
        .filter(|e| is_addressable_employee(e))
        .collect();
    let project = match conv.auto_scope {
        Some(AutoScope::Project) => conv
            .project_id
            .as_ref()
            .and_then(|pid| read.project(pid).ok().flatten()),
        _ => None,
    };
    Ok(members_from_directory(
        conv,
        &owner,
        &active,
        project.as_ref(),
    ))
}

pub(super) fn members_from_directory(
    conv: &ConversationRecord,
    owner: &Id,
    active: &[&Employee],
    project: Option<&Project>,
) -> Vec<Id> {
    match conv.auto_scope {
        Some(AutoScope::Organization) => active.iter().map(|e| e.id.clone()).collect(),
        Some(AutoScope::Team) => {
            let tid = conv.team_id.as_ref();
            active
                .iter()
                .filter(|e| tid == Some(&e.home_team_id) || &e.id == owner)
                .map(|e| e.id.clone())
                .collect()
        }
        Some(AutoScope::Project) => active
            .iter()
            .filter(|e| {
                &e.id == owner
                    || project.is_some_and(|p| {
                        e.home_team_id == p.owner_team_id
                            || p.contributing_team_ids.contains(&e.home_team_id)
                    })
            })
            .map(|e| e.id.clone())
            .collect(),
        None | Some(_) => {
            let active_ids: BTreeSet<&Id> = active.iter().map(|e| &e.id).collect();
            conv.memberships
                .iter()
                .filter(|m| m.left_at.is_none() && active_ids.contains(&m.employee_id))
                .map(|m| m.employee_id.clone())
                .collect()
        }
    }
}

pub(crate) fn all_conversations_including_auto(
    read: &impl MessagingRead,
    now_utc: &str,
) -> Result<Vec<ConversationRecord>, org_store::EngineError> {
    conversation_catalog_including_auto(read, now_utc, true)
}

pub(super) fn conversation_catalog_including_auto(
    read: &impl MessagingRead,
    now_utc: &str,
    include_children: bool,
) -> Result<Vec<ConversationRecord>, org_store::EngineError> {
    conversation_catalog_with_projects(read, now_utc, include_children)
        .map(|(channels, _)| channels)
}

pub(super) fn conversation_catalog_with_projects(
    read: &impl MessagingRead,
    now_utc: &str,
    include_children: bool,
) -> Result<(Vec<ConversationRecord>, Vec<Project>), org_store::EngineError> {
    let mut all = read.conversation_catalog(include_children)?;
    let (virtual_channels, projects) = virtual_channels_missing_from(read, &all, now_utc)?;
    all.extend(virtual_channels);
    all.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok((all, projects))
}
