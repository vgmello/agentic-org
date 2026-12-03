//! Organization replay: bounded receipt reads and hydration of only the page's entities.

use std::collections::{BTreeMap, BTreeSet};

use org_proto::msg::Meta;
use org_proto::org::{OrgChange, OrgChangedData, Position};
use org_proto::{Actor as WireActor, ActorKind};
use org_store::{EngineError, Id, Receipt, StoreError};

use crate::organization::{
    ports::OrganizationRead,
    records::{EmployeeKind, EmployeeStatus},
    replay::{receipt_generation, ReplayRequired, MAX_REPLAY_PAGE},
};
use crate::projects::ports::ProjectsRead;
use crate::store::open::ReadOp;
use crate::structure::snapshot;
use crate::tasks::ports::TasksRead;

/// Reads committed organization changes after an exclusive generation. The page and
/// all its hydration facts come from one consistent projection snapshot.
pub struct OrgChangesAfterRead {
    pub owner: Id,
    pub after_seq: u64,
    pub limit: usize,
}

/// Checks whether replay can start without crossing missing or duplicate generations.
/// The protocol maps `false` to its existing `snapshot_required` response.
pub struct OrgReplayCanResumeRead {
    pub after: Position,
}

impl ReadOp for OrgReplayCanResumeRead {
    type Out = bool;

    fn read<S: TasksRead>(self, read: &S) -> Result<bool, StoreError> {
        // The office issues positions in its one epoch; any other is not a resume point.
        if self.after != snapshot::position(self.after.seq) {
            return Ok(false);
        }
        // Admission covers every row a delivery page could inspect. A shorter probe
        // could accept a cursor whose larger first delivery fails before emitting it,
        // causing endless accept/close/reconnect instead of snapshot_required.
        Ok(checked_page(read, self.after.seq, MAX_REPLAY_PAGE)?.is_some())
    }
}

impl ReadOp for OrgChangesAfterRead {
    type Out = Result<Vec<OrgChangedData>, ReplayRequired>;

    fn read<S: TasksRead>(self, read: &S) -> Result<Self::Out, StoreError> {
        if self.limit == 0 {
            return Ok(Ok(Vec::new()));
        }
        let Some(receipts) = checked_page(read, self.after_seq, self.limit.min(MAX_REPLAY_PAGE))?
        else {
            return Ok(Err(ReplayRequired));
        };
        let hydration = hydrate(read, &self.owner, &receipts)?;
        Ok(Ok(receipts
            .into_iter()
            .map(|receipt| {
                let seq = receipt_generation(&receipt).expect("checked page has generations");
                let reply: Meta = serde_json::from_slice(&receipt.reply)
                    .expect("checked generation belongs to a JSON object");
                let actor = match receipt.actor {
                    org_store::Actor::Employee(id) => Some(WireActor {
                        kind: ActorKind::Human,
                        member: id.to_string(),
                    }),
                    org_store::Actor::System => None,
                };
                OrgChangedData {
                    position: snapshot::position(seq),
                    command_id: receipt.id.to_string(),
                    changes: map_receipt_to_org_changes(
                        &receipt.kind,
                        &reply,
                        &hydration.teams,
                        &hydration.members,
                        &hydration.projects,
                    ),
                    actor,
                }
            })
            .collect()))
    }
}

/// One row of lookahead prevents advancing a seq-only cursor past an unseen duplicate
/// at a page boundary. An internal gap is refused too; reconnect then asks for a snapshot.
fn checked_page(
    read: &impl OrganizationRead,
    after: u64,
    limit: usize,
) -> Result<Option<Vec<Receipt>>, EngineError> {
    let state = read.org_replay_state()?;
    if after < state.floor || after > state.head {
        return Ok(None);
    }
    let mut previous = if after == 0 && state.has_creation {
        1
    } else {
        after
    };
    let mut receipts = read.org_receipts_after(after, limit + 1)?;
    for receipt in &receipts {
        let Some(seq) = receipt_generation(receipt) else {
            return Ok(None);
        };
        if Some(seq) != previous.checked_add(1) || seq > state.head {
            return Ok(None);
        }
        previous = seq;
    }
    if receipts.len() <= limit && previous < state.head {
        return Ok(None);
    }
    receipts.truncate(limit);
    Ok(Some(receipts))
}

#[derive(Default)]
struct Hydration {
    teams: BTreeMap<String, org_proto::Team>,
    members: BTreeMap<String, org_proto::Member>,
    projects: BTreeMap<String, org_proto::Project>,
}

fn hydrate(
    read: &impl ProjectsRead,
    owner: &Id,
    receipts: &[Receipt],
) -> Result<Hydration, EngineError> {
    let mut teams = BTreeSet::new();
    let mut members = BTreeSet::new();
    let mut projects = BTreeSet::new();
    for receipt in receipts {
        let reply: Meta =
            serde_json::from_slice(&receipt.reply).expect("checked page has JSON objects");
        let id = entity_id(&reply);
        match receipt.kind.as_str() {
            "organization.decide_team_limit_request" if reply.contains_key("team_revision") => {
                if let Some(id) = reply.get("team_id").and_then(|v| v.as_str()) {
                    teams.insert(id.to_owned());
                }
            }
            "organization.create_team"
            | "organization.update_team"
            | "organization.move_team"
            | "organization.set_team_max_members" => {
                teams.insert(id.to_owned());
            }
            "organization.add_person"
            | "organization.update_person"
            | "organization.move_person"
            | "organization.set_may_hire"
            | "organization.hire_agent"
            | "organization.confirm_hire"
            | "organization.update_agent"
            | "organization.rename_handle"
            | "organization.move_agent"
            | "organization.set_agent_status"
            | "organization.upsert_agent_execution"
            | "organization.ensure_chief_of_staff" => {
                members.insert(id.to_owned());
            }
            "organization.create_project"
            | "organization.add_project_team"
            | "organization.remove_project_team" => {
                projects.insert(id.to_owned());
            }
            _ => {}
        }
    }
    let mut out = Hydration::default();
    for text in teams {
        let Ok(id) = Id::parse(&text) else { continue };
        if let Some(team) = read.team(&id)?.filter(|t| t.is_active()) {
            out.teams.insert(text, snapshot::team(team));
        }
    }
    if !members.is_empty() {
        let hq = read.hq_office()?.map(|office| office.id);
        for text in members {
            let Ok(id) = Id::parse(&text) else { continue };
            let Some(employee) = read
                .employee(&id)?
                .filter(|employee| employee.status != EmployeeStatus::Inactive)
            else {
                continue;
            };
            let (office, execution) = if employee.kind == EmployeeKind::Agent {
                (
                    read.hired_agent_office(&id)?.or_else(|| hq.clone()),
                    read.agent_execution(&id)?,
                )
            } else {
                (None, None)
            };
            out.members.insert(
                text,
                snapshot::member(
                    &employee,
                    owner,
                    office.as_ref().map(Id::as_str),
                    execution.as_ref(),
                ),
            );
        }
    }
    for text in projects {
        let Ok(id) = Id::parse(&text) else { continue };
        if let Some(project) = read.project(&id)? {
            out.projects
                .insert(text, snapshot::project_summary(&project));
        }
    }
    Ok(out)
}

fn entity_id(reply: &Meta) -> &str {
    reply
        .get("id")
        .or_else(|| reply.get("employee_id"))
        .or_else(|| reply.get("project_id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
}

fn map_receipt_to_org_changes(
    kind: &str,
    reply: &Meta,
    teams: &BTreeMap<String, org_proto::Team>,
    members: &BTreeMap<String, org_proto::Member>,
    projects: &BTreeMap<String, org_proto::Project>,
) -> Vec<OrgChange> {
    if kind == "organization.decide_team_limit_request" {
        return reply
            .get("team_revision")
            .and_then(|_| reply.get("team_id").and_then(|v| v.as_str()))
            .and_then(|tid| teams.get(tid))
            .map(|t| vec![OrgChange::TeamUpserted { team: t.clone() }])
            .unwrap_or_default();
    }
    let entity_id = entity_id(reply);
    if entity_id.is_empty() {
        return Vec::new();
    }
    match kind {
        "organization.create_team"
        | "organization.update_team"
        | "organization.move_team"
        | "organization.set_team_max_members" => teams
            .get(entity_id)
            .map(|t| vec![OrgChange::TeamUpserted { team: t.clone() }])
            .unwrap_or_else(|| {
                vec![OrgChange::TeamDeleted {
                    team_id: entity_id.to_owned(),
                }]
            }),
        "organization.archive_team" => vec![OrgChange::TeamDeleted {
            team_id: entity_id.to_owned(),
        }],
        "organization.add_person"
        | "organization.update_person"
        | "organization.move_person"
        | "organization.set_may_hire"
        | "organization.hire_agent"
        | "organization.confirm_hire"
        | "organization.update_agent"
        | "organization.rename_handle"
        | "organization.move_agent"
        | "organization.set_agent_status"
        | "organization.upsert_agent_execution"
        | "organization.ensure_chief_of_staff" => members
            .get(entity_id)
            .map(|m| {
                vec![OrgChange::MemberUpserted {
                    member: Box::new(m.clone()),
                }]
            })
            .unwrap_or_else(|| {
                vec![OrgChange::MemberRemoved {
                    member_id: entity_id.to_owned(),
                }]
            }),
        "organization.deactivate_person" | "organization.offboard_agent" => {
            vec![OrgChange::MemberRemoved {
                member_id: entity_id.to_owned(),
            }]
        }
        "organization.create_project"
        | "organization.add_project_team"
        | "organization.remove_project_team" => projects
            .get(entity_id)
            .map(|p| vec![OrgChange::ProjectUpserted { project: p.clone() }])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
