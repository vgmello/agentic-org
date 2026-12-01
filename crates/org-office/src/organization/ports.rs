//! The organization family's two ports. An engine implements both once: the read port for
//! its transaction and its snapshot, the write port for its transaction. Decisions read
//! through the first; the projector writes through the second. Neither names a database.
//!
//! The ports hold no rule: an engine without constraints (the memory engine) is as valid
//! as one with them. The rules are in the decisions and in the projector's `validate`.

use std::collections::BTreeMap;

use org_store::{CoreRead, DurablePath, Engine, EngineError, Id, Receipt, StoreError};

use super::replay::ReplayState;

use super::records::{
    AgentExecutionConfig, Employee, HireRequest, ModelProfile, Office, OfficeCode, Organization,
    ProviderConnection, Repository, Role, Team, TeamAllocation, TeamCounter, TeamLimitRequest,
    WatchingModelSetting,
};

/// The deepest team tree a chain is followed through. A path cannot hold more.
pub const MAX_TEAM_DEPTH: usize = 16;

/// A row of `record_refs`: a record other families may refer to by kind and ID.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct RecordRef {
    pub kind: String,
    pub id: Id,
    pub is_deleted: bool,
}

pub trait OrganizationRead: CoreRead {
    /// The directory generation of this view: the organization stream's high-water as of
    /// the last committed batch. A snapshot returns the generation of what it shows.
    fn generation(&self) -> Result<u64, EngineError> {
        let cursor = self.cursor()?;
        Ok(cursor.map_or(0, |cursor| cursor.high_waters.organization))
    }

    fn organization(&self) -> Result<Option<Organization>, EngineError>;
    /// In the order of `repositories.yaml`.
    fn repositories(&self) -> Result<Vec<Repository>, EngineError>;
    fn office(&self, id: &Id) -> Result<Option<Office>, EngineError>;
    /// In order of ID.
    fn offices(&self) -> Result<Vec<Office>, EngineError>;
    /// Every code HQ has issued, current and retired, in the order of the file.
    fn office_codes(&self) -> Result<Vec<OfficeCode>, EngineError>;
    fn role(&self, id: &Id) -> Result<Option<Role>, EngineError>;
    /// In order of ID.
    fn roles(&self) -> Result<Vec<Role>, EngineError>;
    fn team(&self, id: &Id) -> Result<Option<Team>, EngineError>;
    fn team_by_number(&self, number: u64) -> Result<Option<Team>, EngineError>;
    /// In order of ID.
    fn teams(&self) -> Result<Vec<Team>, EngineError>;
    fn employee(&self, id: &Id) -> Result<Option<Employee>, EngineError>;
    /// In order of ID.
    fn employees(&self) -> Result<Vec<Employee>, EngineError>;
    /// Whether any employee, of any status, has this handle.
    fn handle_in_use(&self, handle: &str) -> Result<bool, EngineError>;
    fn hire_request(&self, id: &Id) -> Result<Option<HireRequest>, EngineError>;
    /// In order of ID.
    fn hire_requests(&self) -> Result<Vec<HireRequest>, EngineError>;
    fn team_limit_request(&self, id: &Id) -> Result<Option<TeamLimitRequest>, EngineError>;
    /// In order of ID.
    fn team_limit_requests(&self) -> Result<Vec<TeamLimitRequest>, EngineError>;
    fn agent_execution(
        &self,
        employee_id: &Id,
    ) -> Result<Option<AgentExecutionConfig>, EngineError>;
    /// In order of employee ID.
    fn agent_executions(&self) -> Result<Vec<AgentExecutionConfig>, EngineError>;
    fn provider_connection(&self, id: &Id) -> Result<Option<ProviderConnection>, EngineError>;
    /// In order of ID.
    fn provider_connections(&self) -> Result<Vec<ProviderConnection>, EngineError>;
    fn model_profile(&self, id: &Id) -> Result<Option<ModelProfile>, EngineError>;
    /// In order of ID.
    fn model_profiles(&self) -> Result<Vec<ModelProfile>, EngineError>;
    fn watching_model(&self) -> Result<Option<WatchingModelSetting>, EngineError>;
    fn team_counter(&self) -> Result<Option<TeamCounter>, EngineError>;
    /// In order of number.
    fn team_allocations(&self) -> Result<Vec<TeamAllocation>, EngineError>;
    /// In order of kind, then ID.
    fn record_refs(&self) -> Result<Vec<RecordRef>, EngineError>;

    /// Completed organization receipts after an exclusive generation, ordered by
    /// `(generation, ordinal, operation_id)`, excluding creation. The adapter seeks an
    /// index and reads at most `min(limit, MAX_REPLAY_PAGE + 1)` rows, including lookahead.
    fn org_receipts_after(&self, after_seq: u64, limit: usize)
        -> Result<Vec<Receipt>, EngineError>;
    /// Indexed resume evidence, including ambiguous historical receipts, from this view.
    fn org_replay_state(&self) -> Result<ReplayState, EngineError>;
    /// The one HQ office, without reading the full office directory.
    fn hq_office(&self) -> Result<Option<Office>, EngineError>;
    /// The only active person, or `None` when there are zero or at least two. Reads at
    /// most two matching IDs; used by the existing owner-resolution choke-point.
    fn sole_active_person_id(&self) -> Result<Option<Id>, EngineError>;
    /// The enrolled office selected by a completed hire for this employee. `None`
    /// preserves the snapshot's HQ fallback, including a proposed office no longer enrolled.
    fn hired_agent_office(&self, employee: &Id) -> Result<Option<Id>, EngineError>;

    /// The code `office` creates task references with: its one code that is not retired.
    fn office_code(&self, office: &Id) -> Result<Option<OfficeCode>, EngineError> {
        let mut codes = self.office_codes()?.into_iter();
        Ok(codes.find(|code| code.retired_at.is_none() && code.office_id == *office))
    }

    /// The teams from the top-level one down to `id`, which is the last. `None` when the
    /// team or one above it is missing, or the chain is deeper than [`MAX_TEAM_DEPTH`]
    /// (which a cycle is).
    fn team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError> {
        let mut chain = Vec::new();
        let mut next = Some(id.clone());
        while let Some(id) = next {
            let Some(team) = self.team(&id)? else {
                return Ok(None);
            };
            if chain.len() == MAX_TEAM_DEPTH {
                return Ok(None);
            }
            chain.push(id);
            next = team.parent_team_id;
        }
        chain.reverse();
        Ok(Some(chain))
    }
}

/// Row upserts and removals, one pair per record kind. A put replaces the row of the same
/// key whole. `put_organization` and `put_team` also keep the record's `record_refs` row,
/// and their removals drop it.
pub trait OrganizationWrite: OrganizationRead {
    fn put_organization(&mut self, record: &Organization) -> Result<(), EngineError>;
    fn remove_organization(&mut self) -> Result<(), EngineError>;
    /// Replaces every repository row: the file is the list. An empty list removes them.
    fn put_repositories(&mut self, records: &[Repository]) -> Result<(), EngineError>;
    fn put_office(&mut self, record: &Office) -> Result<(), EngineError>;
    fn remove_office(&mut self, id: &Id) -> Result<(), EngineError>;
    /// Replaces every office-code row: the file is the list. An empty list removes them.
    fn put_office_codes(&mut self, records: &[OfficeCode]) -> Result<(), EngineError>;
    fn put_role(&mut self, record: &Role) -> Result<(), EngineError>;
    fn remove_role(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_team(&mut self, record: &Team) -> Result<(), EngineError>;
    fn remove_team(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_employee(&mut self, record: &Employee) -> Result<(), EngineError>;
    fn remove_employee(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_hire_request(&mut self, record: &HireRequest) -> Result<(), EngineError>;
    fn remove_hire_request(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_team_limit_request(&mut self, record: &TeamLimitRequest) -> Result<(), EngineError>;
    fn remove_team_limit_request(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_agent_execution(&mut self, record: &AgentExecutionConfig) -> Result<(), EngineError>;
    fn remove_agent_execution(&mut self, employee_id: &Id) -> Result<(), EngineError>;
    fn put_provider_connection(&mut self, record: &ProviderConnection) -> Result<(), EngineError>;
    fn remove_provider_connection(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_model_profile(&mut self, record: &ModelProfile) -> Result<(), EngineError>;
    fn remove_model_profile(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_watching_model(&mut self, record: &WatchingModelSetting) -> Result<(), EngineError>;
    fn remove_watching_model(&mut self) -> Result<(), EngineError>;
    fn put_team_counter(&mut self, record: &TeamCounter) -> Result<(), EngineError>;
    fn remove_team_counter(&mut self) -> Result<(), EngineError>;
    fn put_team_allocation(&mut self, record: &TeamAllocation) -> Result<(), EngineError>;
    fn remove_team_allocation(&mut self, number: u64) -> Result<(), EngineError>;
}

/// One file another family keeps homed in a team, moved with the team when its chain changes:
/// its path under the old chain, its path under the new one (`None` when no path can hold the
/// new chain) and its bytes, unchanged.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TeamHomedMove {
    pub from: Result<DurablePath, StoreError>,
    pub to: Option<DurablePath>,
    pub bytes: Vec<u8>,
}

/// What the organization's decisions must see of the families built on it: the projects (an
/// ID in use, a team an active project still names) and the files they keep homed in a team.
/// The organization declares this port and never reads those families itself; the projects
/// family answers it for every engine view that reads projects (`crate::projects::ports`).
pub trait TeamDependents: OrganizationRead {
    /// Whether a project has this ID.
    fn project_exists(&self, id: &Id) -> Result<bool, EngineError>;
    /// Whether an active project names `team` as its owner or a contributing team.
    fn team_in_active_project(&self, team: &Id) -> Result<bool, EngineError>;
    /// Every file homed in a team of `chains` (team ID to its old and new chain), in the order
    /// the family keeps them.
    fn team_homed_moves(
        &self,
        chains: &BTreeMap<Id, (Vec<Id>, Vec<Id>)>,
    ) -> Result<Vec<TeamHomedMove>, EngineError>;
}

/// An engine the organization family runs on: both ports, where the store needs them.
pub trait OrganizationEngine: Engine<Tx: OrganizationWrite, Snapshot: OrganizationRead> {}

impl<E> OrganizationEngine for E where E: Engine<Tx: OrganizationWrite, Snapshot: OrganizationRead> {}
