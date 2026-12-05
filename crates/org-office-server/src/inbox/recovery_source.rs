//! Read-only Inbox source for active agents currently blocked in `recovery_required` (`T-A417`).

use std::collections::HashMap;
use std::sync::Arc;

use org_office::Office;
use org_office_sessions::{RecoveryRequiredSession, SessionManager};
use org_proto::inbox::{
    Action, InboxClears, InboxCounts, InboxItem, InboxKind, InboxState, Open, OpenTarget,
};
use org_proto::sessions::MemberSessionClearStall;
use org_proto::{AgentStatus, ApiError, Call, ErrorCode, Member, MemberKind};
use org_redact::sanitize::sanitize_single_line_display;
use serde_json::{json, Map};

use super::approvals_source::{ensure_live_owner_in_snapshot, matches_scope_filters};
use super::{Query, Source, SourceFailure, SourceRead};

/// Owner Inbox source exposing live/persisted `recovery_required` sessions as `Problem` cards.
pub(crate) struct RecoveryInboxSource {
    office: Arc<Office>,
    sessions: Arc<SessionManager>,
}

impl RecoveryInboxSource {
    pub(crate) fn new(office: Arc<Office>, sessions: Arc<SessionManager>) -> Self {
        Self { office, sessions }
    }

    pub(crate) fn read_for_caller(
        &self,
        caller_id: &str,
        query: &Query<'_>,
    ) -> Result<SourceRead, ApiError> {
        let stuck = self.sessions.recovery_required_sessions_for(caller_id)?;
        let snapshot = self.office.org_snapshot().map_err(|error| {
            crate::logged("inbox.recovery", &error);
            ApiError::new(ErrorCode::StorageError, "org snapshot unavailable")
        })?;
        ensure_live_owner_in_snapshot(&snapshot, caller_id)?;
        let active: HashMap<&str, &Member> = snapshot
            .members
            .iter()
            .filter(|m| {
                m.kind == MemberKind::Agent
                    && m.agent
                        .as_ref()
                        .is_some_and(|p| p.status == AgentStatus::Active)
            })
            .map(|m| (m.id.as_str(), m))
            .collect();
        let matched: Vec<_> = stuck
            .iter()
            .filter_map(|e| active.get(e.employee_id.as_str()).copied().map(|m| (e, m)))
            .collect();
        let count = matched.len() as u64;
        let counts = InboxCounts {
            problems: count,
            total: count,
            ..Default::default()
        };
        let wants_items = count > 0
            && query.limit > 0
            && query.state == InboxState::Open
            && query.kinds.is_none_or(|k| k.contains(&InboxKind::Problem));
        if !wants_items {
            return Ok(SourceRead {
                items: Vec::new(),
                counts,
            });
        }
        let office_id = &self.office.info().office_id;
        let mut items: Vec<_> = matched
            .into_iter()
            .filter(|(_, m)| matches_scope_filters(&snapshot, m.home_team_id.as_deref(), query))
            .map(|(e, m)| build_recovery_item(office_id, e, m))
            .filter(|i| query.after.is_none_or(|a| a.admits(i)) && query.admits_files(i))
            .collect();
        items.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.reference.cmp(&b.reference))
        });
        items.truncate(query.limit.min(500));
        Ok(SourceRead { items, counts })
    }
}

impl Source for RecoveryInboxSource {
    fn name(&self) -> &'static str {
        "recovery"
    }

    fn read(&self, query: &Query<'_>) -> Result<SourceRead, SourceFailure> {
        self.read_for_caller(&self.office.effective_owner_member_id(), query)
            .map_err(|_| SourceFailure)
    }
}

fn clean(raw: &str) -> String {
    sanitize_single_line_display(&org_redact::redact_text(raw, &[]))
}

fn build_recovery_item(office_id: &str, entry: &RecoveryRequiredSession, m: &Member) -> InboxItem {
    let safe_name = clean(&m.name);
    let summary = format!(
        "{} requires manual recovery",
        if safe_name.is_empty() {
            "Agent"
        } else {
            &safe_name
        }
    );
    let member_ref = m
        .handle
        .as_deref()
        .map(clean)
        .filter(|h| !h.is_empty())
        .map(|h| format!("@{h}"))
        .unwrap_or_else(|| entry.employee_id.clone());
    let mut parts: Vec<String> = entry
        .reason
        .as_deref()
        .map(clean)
        .filter(|r| !r.is_empty())
        .into_iter()
        .collect();
    if entry.pending_wake_count > 0 {
        parts.push(format!("{} pending wakes", entry.pending_wake_count));
    }
    parts.push(format!(
        "Run `agentic-org agent clear-stall --member {member_ref}`"
    ));
    let params = Map::from_iter([("employee_id".into(), json!(entry.employee_id))]);
    let clear = Action::Call {
        label: "Clear recovery lock".into(),
        op: MemberSessionClearStall::METHOD.into(),
        params,
        fresh: vec!["command_id".into()],
        input: None,
    };
    let open = Action::Open {
        label: "Open agent".into(),
        open: Open {
            target: OpenTarget::Member,
            id: entry.employee_id.clone(),
        },
    };
    InboxItem {
        reference: format!("{office_id}:recovery:{}", entry.employee_id),
        source: "recovery".into(),
        kind: InboxKind::Problem,
        member: Some(entry.employee_id.clone()),
        member_name: (!safe_name.is_empty()).then_some(safe_name),
        project: None,
        team: m.home_team_id.clone(),
        summary,
        context: Some(parts.join(" · ")),
        recommendation: None,
        options: None,
        questions: None,
        created_at_ms: entry
            .updated_at
            .as_deref()
            .and_then(org_office::parse_rfc3339_ms),
        expires_at_ms: None,
        state: InboxState::Open,
        handled_at_ms: None,
        outcome: None,
        clears: InboxClears::Unblocked,
        dismissable: false,
        actions: vec![clear, open],
        attachments: Vec::new(),
        work_ref: None,
        command_preview: None,
    }
}

#[cfg(test)]
mod tests;
