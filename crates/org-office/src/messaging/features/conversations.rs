//! Conversation summaries and listings, including the virtual auto channels.

use std::collections::BTreeMap;

use org_proto::chat::{
    ChatChannelsParams, ChatChannelsResult, ChatConversationsParams, ChatConversationsResult,
    ConversationKind, ConversationMembershipView, ConversationPinView, ConversationSummary,
};
use org_proto::{ApiError, ErrorCode};
use org_store::{EngineError, Id};

use crate::messaging::{
    auto_channels::{
        active_member, conversation_catalog_with_projects, effective_auto_members,
        is_addressable_employee, members_from_directory,
    },
    ports::{ConversationActivity, MessagingRead},
    records::ConversationRecord,
};
use crate::organization::records::Employee;
use crate::projects::records::Project;

pub(super) fn summarize_conversation(
    read: &impl MessagingRead,
    conv: &ConversationRecord,
    viewer: &Id,
    owner: &Id,
) -> Result<ConversationSummary, EngineError> {
    let mut activity = read.conversation_activity(std::slice::from_ref(&conv.id), viewer)?;
    let employees = read.employees()?;
    let employees_by_id: BTreeMap<&Id, &Employee> = employees.iter().map(|e| (&e.id, e)).collect();
    let effective = if conv.auto_scope.is_some() {
        effective_auto_members(read, conv, owner)?
    } else {
        Vec::new()
    };
    Ok(summary(
        conv,
        viewer,
        effective,
        activity.remove(&conv.id).unwrap_or_default(),
        &employees_by_id,
    ))
}

fn membership_view(
    employee_id: &Id,
    joined_at: String,
    left_at: Option<String>,
    employees: &BTreeMap<&Id, &Employee>,
) -> ConversationMembershipView {
    let employee = employees.get(employee_id).copied();
    let display_name = employee
        .map(|e| e.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let former = employee.is_some_and(|e| !is_addressable_employee(e));
    ConversationMembershipView {
        employee_id: employee_id.as_str().to_owned(),
        display_name,
        former,
        joined_at,
        left_at,
    }
}

fn summary(
    conv: &ConversationRecord,
    viewer: &Id,
    effective: Vec<Id>,
    activity: ConversationActivity,
    employees: &BTreeMap<&Id, &Employee>,
) -> ConversationSummary {
    let is_member = effective.contains(viewer) || active_member(conv, viewer);

    let mut members: Vec<ConversationMembershipView> = conv
        .memberships
        .iter()
        .map(|m| {
            membership_view(
                &m.employee_id,
                m.joined_at.clone(),
                m.left_at.clone(),
                employees,
            )
        })
        .collect();
    if conv.auto_scope.is_some() {
        for eid in effective {
            if !members.iter().any(|m| m.employee_id == eid.as_str()) {
                members.push(membership_view(
                    &eid,
                    conv.created_at.clone(),
                    None,
                    employees,
                ));
            }
        }
    }

    ConversationSummary {
        id: conv.id.as_str().to_owned(),
        kind: conv.kind,
        name: conv.name.clone(),
        auto_scope: conv.auto_scope,
        team_id: conv.team_id.as_ref().map(|i| i.as_str().to_owned()),
        project_id: conv.project_id.as_ref().map(|i| i.as_str().to_owned()),
        archived: conv.archived,
        revision: conv.revision,
        created_at: conv.created_at.clone(),
        members,
        pins: conv
            .pins
            .iter()
            .map(|p| ConversationPinView {
                message_id: p.message_id.clone(),
                pinned_by: p.pinned_by.as_str().to_owned(),
                pinned_at: p.pinned_at.clone(),
            })
            .collect(),
        unread_count: activity.unread_count,
        new_message_count: activity.new_message_count,
        last_read_message_id: activity.last_read_message_id,
        last_read_at: activity.last_read_at,
        last_message_id: activity.last_message_id,
        last_message_at: activity.last_message_at,
        is_member,
    }
}

fn summaries(
    read: &impl MessagingRead,
    mut conversations: Vec<ConversationRecord>,
    projects: &[Project],
    viewer: &Id,
    owner: &Id,
    unread_only: bool,
) -> Result<Vec<ConversationSummary>, EngineError> {
    let ids: Vec<Id> = conversations.iter().map(|conv| conv.id.clone()).collect();
    let mut activity = read.conversation_activity(&ids, viewer)?;
    if unread_only {
        conversations.retain(|conv| {
            activity
                .get(&conv.id)
                .is_some_and(|row| row.unread_count > 0 || row.new_message_count > 0)
        });
    }
    read.load_conversation_children(&mut conversations)?;
    let employees = if !conversations.is_empty() {
        read.employees()?
    } else {
        Vec::new()
    };
    let employees_by_id: BTreeMap<&Id, &Employee> = employees.iter().map(|e| (&e.id, e)).collect();
    let active: Vec<_> = employees
        .iter()
        .filter(|e| is_addressable_employee(e))
        .collect();
    let projects: BTreeMap<_, _> = projects
        .iter()
        .map(|project| (&project.id, project))
        .collect();
    Ok(conversations
        .iter()
        .map(|conv| {
            let effective = if conv.auto_scope.is_some() {
                let project = conv
                    .project_id
                    .as_ref()
                    .and_then(|id| projects.get(id).copied());
                members_from_directory(conv, owner, &active, project)
            } else {
                Vec::new()
            };
            summary(
                conv,
                viewer,
                effective,
                activity.remove(&conv.id).unwrap_or_default(),
                &employees_by_id,
            )
        })
        .collect())
}

pub fn list_channels(
    read: &impl MessagingRead,
    viewer: &Id,
    owner: &Id,
    params: &ChatChannelsParams,
    now_utc: &str,
) -> Result<ChatChannelsResult, org_store::EngineError> {
    let (mut all, projects) = conversation_catalog_with_projects(read, now_utc, false)?;
    all.retain(|conv| {
        conv.kind == ConversationKind::Channel && (params.include_archived || !conv.archived)
    });
    let channels = summaries(read, all, &projects, viewer, owner, params.unread_only)?;
    Ok(ChatChannelsResult { channels })
}

pub fn list_conversations(
    read: &impl MessagingRead,
    viewer: &Id,
    owner: &Id,
    params: &ChatConversationsParams,
    now_utc: &str,
) -> Result<ChatConversationsResult, org_store::EngineError> {
    let (mut all, projects) = conversation_catalog_with_projects(read, now_utc, false)?;
    // Private conversations use stored memberships. Check the viewer's
    // addressability once before including any of those rows in activity reads.
    let mut memberships = if viewer == owner {
        Default::default()
    } else {
        read.active_conversation_memberships(viewer)?
    };
    if !memberships.is_empty()
        && !read
            .employee(viewer)?
            .is_some_and(|employee| is_addressable_employee(&employee))
    {
        memberships.clear();
    }
    all.retain(|conv| {
        (params.include_archived || !conv.archived)
            && (conv.kind == ConversationKind::Channel
                || viewer == owner
                || memberships.contains(&conv.id))
    });
    let conversations = summaries(read, all, &projects, viewer, owner, false)?;
    Ok(ChatConversationsResult {
        conversations,
        org_position: crate::structure::snapshot::position(read.generation()?),
        messaging_position: Default::default(),
    })
}

/// Resolves a channel by UUIDv7 ID, `#name`, or plain name (case-insensitive).
pub(super) fn find_channel(
    all: &[ConversationRecord],
    reference: &str,
) -> Result<Option<ConversationRecord>, ApiError> {
    let trimmed = reference.trim();
    if let Ok(id) = Id::parse(trimmed) {
        if let Some(found) = all
            .iter()
            .find(|c| c.kind == ConversationKind::Channel && c.id == id)
        {
            return Ok(Some(found.clone()));
        }
    }
    let clean = trimmed.trim_start_matches('#').to_lowercase();
    let mut matches = all.iter().filter(|c| {
        c.kind == ConversationKind::Channel
            && c.name.as_deref().is_some_and(|n| n.to_lowercase() == clean)
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "ambiguous channel reference; use the exact UUIDv7",
        ));
    }
    Ok(first.cloned())
}
