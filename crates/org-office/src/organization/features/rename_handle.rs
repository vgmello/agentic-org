//! Renaming a member's handle in place (`TASK-389`). The member keeps its ID, and with it its
//! history, sessions and bindings; the handle is only its address. The old handle is retired in
//! `organization.yaml` and never given again, so an old `@mention` never reaches someone else.
//! No alias is kept: the old handle stops resolving at once (AGENTS.md rule 7).

use org_docs::MAX_FRONT_MATTER_BYTES;
use org_store::{Actor, Change, Engine, Id, OfficeIdentity, Refusal, UnitOfWork};
use serde::Serialize;

use super::{
    authority::{admit_active_employee, may_manage_employee},
    changed, invalid,
    shared::{check_revision, profile_file, reject, touched},
    stable, Feature, Op, RejectCode, NOT_AUTHORIZED,
};
use crate::organization::{
    ports::{OrganizationRead, TeamDependents},
    records::{self, Employee, EmployeeStatus},
};

#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct RenameHandle {
    pub id: Id,
    pub expected_revision: u64,
    pub handle: String,
}

impl Feature for RenameHandle {
    const OP: Op = Op::RenameHandle;

    fn decide<E: Engine>(
        &self,
        uow: &mut UnitOfWork<'_, E>,
        here: &OfficeIdentity,
        owner: &Id,
        by: &Actor,
    ) -> Result<Change, Refusal>
    where
        E::Tx: TeamDependents,
    {
        decide(uow, here, owner, by, self)
    }
}

pub fn decide<E: Engine>(
    uow: &mut UnitOfWork<'_, E>,
    here: &OfficeIdentity,
    owner: &Id,
    by: &Actor,
    command: &RenameHandle,
) -> Result<Change, Refusal>
where
    E::Tx: OrganizationRead,
{
    stable(&command.id, "the member's ID")?;
    let admitted = admit_active_employee(uow, here, by)?;
    // Nobody renames themselves: the owner, or a person above the member, does.
    if admitted.actor.id == command.id {
        return invalid(NOT_AUTHORIZED);
    }
    let view = uow.view();
    let Some(member) = view.employee(&command.id)? else {
        return reject(RejectCode::NotFound, "no such member");
    };
    if !may_manage_employee(view, owner, &admitted.actor, &member)? {
        return invalid(NOT_AUTHORIZED);
    }
    if member.status == EmployeeStatus::Inactive {
        return reject(RejectCode::InvalidRequest, "the member is inactive");
    }
    // The product addresses its built-in agents by their fixed handles.
    if let Some(key) = member.builtin_key {
        let reason = format!("{}'s handle cannot be changed", key.described());
        return reject(RejectCode::InvalidRequest, reason);
    }
    if !records::is_handle(&command.handle) {
        let rule = "a handle is lowercase letters, digits, `-`, `_` and inner dots, \
                    and not a reserved word";
        return reject(RejectCode::InvalidName, rule);
    }
    check_revision(member.meta.revision, command.expected_revision)?;
    // Current and retired handles alike: a handle is never given twice.
    if view.handle_in_use(&command.handle)? {
        return reject(
            RejectCode::AlreadyExists,
            "the handle is taken or was used before",
        );
    }
    let Some(chain) = view.team_chain(&member.home_team_id)? else {
        return invalid("the home team has no chain of parents to a top-level team");
    };

    let mut organization = admitted.organization;
    organization.retired_handles.push(member.handle.clone());
    organization.meta = touched(&organization.meta, &admitted.by, admitted.now);
    let org_bytes = records::encode_organization(&organization);
    if org_bytes.len() > MAX_FRONT_MATTER_BYTES {
        let reason = "the organization record has no room to retire another handle";
        return reject(RejectCode::InvalidRequest, reason);
    }
    let updated = Employee {
        handle: command.handle.clone(),
        meta: touched(&member.meta, &admitted.by, admitted.now),
        ..member
    };
    let path = profile_file(&chain, updated.kind, &updated.id)?;
    let reply = changed(&updated.id, updated.meta.revision, admitted.generation);
    Ok(Change::new(Op::RenameHandle.ack())
        .put(path, records::encode_employee(&updated))
        .put(records::organization_path(), org_bytes)
        .reply(reply))
}
