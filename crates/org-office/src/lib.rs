//! # org-office: the office's domain and storage
//!
//! An office is one folder (`<home>/offices/<office-id>/`) holding its identity, its lock
//! and its creation intent, and the organization's data under two data roots, written
//! through one acceptance journal (`docs/design/office-store.md`, ADR-0021). A library with
//! no entry point: `apps/agentic-org-office` runs it.
//!
//! Knows nothing about sockets: callers hand it plain values and get plain values back.
//! [`Office::provision_hq`], [`Office::open`] and [`Office::discard`] are the three ways into
//! a folder. The organization family (`organization_family`) holds the organization's
//! rules; `rules` reads the native protocol's organization commands.

#![forbid(unsafe_code)]

pub use org_accounting as accounting;
/// Attachments: blobs, media validation, staging, the shared family and the private space.
pub mod attachments;
/// The one Phase-1 authorization choke-point for attachments (`TASK-98.1`).
pub mod authz;
pub mod backup;
pub use org_budgets as budgets;
/// The stores an office keeps beside its journal, which agents' sandboxes mask.
pub mod companion_paths;
/// Project delivery & knowledge-graph family (`TASK-55`, `L7`/`L11`): features, Why links,
/// releases, milestones, deployments, changelogs, feature flags, and flag snapshots.
pub mod delivery;
pub mod git;
pub mod hq_creation;
mod organization;
pub use organization::directory;
/// Opening an existing organization from Git repository files (`TASK-39` / R1): the
/// organization's import rules and Entry 1, and their validation through the office store's
/// production projectors.
pub mod import {
    pub use crate::office::import::{clone_and_validate_state, validate_state_dir};
    pub use crate::organization::import::{
        check_git_source, collect_state_files, decide_import, next_office_code, ImportError,
        ImportOrganization, ImportedOrganization, ImportedPerson, ValidatedImport,
        LOCAL_ONLY_NOT_RESTORED,
    };
}
/// The organization family on the office store (`docs/design/office-store.md`): its
/// operations, its records and codec, its two ports and its projector. With the `testkit`
/// feature: its memory port and `organization_conformance_tests!`.
pub mod organization_family {
    pub use crate::organization::chief_of_staff::{chief_of_staff_id, CHIEF_OF_STAFF_CHARTER};
    pub use crate::organization::features::{
        self, add_person, archive_team, create_organization, create_team, deactivate_person,
        move_person, move_team, update_person, update_team, AddPerson, ArchiveTeam, Changed,
        CreateOrganization, CreateTeam, Creator, DeactivatePerson, Edit, Feature, MovePerson,
        MoveTeam, Op, OrgRejection, OrganizationCreated, ProviderConnectionCreated, RejectCode,
        TeamCreated, UpdatePerson, UpdateTeam, HIRE_DENIED, NOT_AUTHORIZED,
    };
    pub use crate::organization::ports::{
        self, OrganizationEngine, OrganizationRead, OrganizationWrite, RecordRef, MAX_TEAM_DEPTH,
    };
    pub use crate::organization::projector::OrganizationFiles;
    pub use crate::organization::records;
    pub use crate::organization::replay;
    #[cfg(any(test, feature = "testkit"))]
    pub use crate::organization::testkit;
    /// The native protocol's side: `org.snapshot` from the records and organization commands
    /// mapped onto the family and back.
    pub use crate::structure::{snapshot, wire};
}
mod error;
mod key;
pub mod messaging;
mod model;
mod office;
mod office_file;
/// The office-local family on the office store: the HQ's wrapped CA key record and the
/// clean-stop marker under `durable/local/offices/<office-id>/`. With the `testkit`
/// feature: a CA fixture.
pub mod office_local;
/// Owner-only filesystem and durability helpers shared with external storage adapters.
pub mod private_fs;
pub use org_private_notes as private_notes;
pub mod processes;
/// The project documentation tree family (`TASK-55`): documents, media and the office-maintained
/// `index.yaml` under `state/projects/<id>/docs/`.
pub mod project_docs;
pub mod projects;
pub use org_providers as providers;
pub mod replication;
/// Universal reviews (`TASK-92.1`, `ADR-0026`, `ADR-0028`): records, durable files, ports, and features.
pub use org_reviews as reviews;
pub mod rules;
/// Unified cross-entity search (`TASK-91`): its consumer-owned ports, documents and ranking.
pub mod search;
mod store;
/// Consumer-owned storage backend and erased engine seams implemented by external engine crates
/// such as `org-office-sqlite` (`TASK-255`).
pub use store::backend::{OfficeStorageBackend, PrivateNotesOpened};
pub use store::erased::{
    BoxedSnapshot, BoxedTx, DynOfficeEngine, OfficeEngineAdapter, OfficeRead, OfficeWrite,
};
/// Companion-store durable folder layout shared by every engine (`TASK-172`).
pub use store::layout as storage_layout;
mod structure;
pub mod tasks;
pub use store::open::messaging_ops::{
    LocalTransitionInput, MailboxCommitInput, MailboxCommitOut, MailboxStored, NotifyCandidateOut,
    OwnerInboxEntry, PeekUnreadOut,
};
#[cfg(any(test, feature = "testkit"))]
pub use store::open::Testing;
/// Opening an office's store on the engine its configuration names, and the operations
/// run on it whichever engine that is.
pub use store::open::{
    open_store, open_store_with_adapter, AddPersonOp, ArchiveTeamOp, CreateOrganizationOp,
    CreateTeamOp, DeactivatePersonOp, DirectoryGeneration, DirectorySnapshot, EngineChoice,
    ImportOrganizationOp, MovePersonOp, MoveTeamOp, OfficeEngine, OfficeStanding, OfficeStore,
    ReadOp, Standing, StoreConfig, StoreOp, StructureOp, TaskGitContext, UpdatePersonOp,
    UpdateTeamOp, PROJECTION_FILE,
};
/// Testkit re-exports of internal store operations and office test harnesses for cross-crate
/// engine conformance suites (`org-office-sqlite`).
#[cfg(any(test, feature = "testkit"))]
pub mod testkit_support {
    pub use crate::office::satellite_testkit;
    pub use crate::office::testkit as office_harness;
    pub use crate::office::Options;
    pub use crate::store::open as store_open;
    pub use crate::tasks::ops as task_domain_ops;
}
mod time;
pub use time::format_rfc3339_ms;
pub use time::parse_rfc3339_ms;

pub use error::{NameError, OfficeError};
pub use key::Key;
pub use model::{NewOffice, OfficeInfo, OfficeRole};
pub use office::{
    ack_message_relay_and_enqueue_receipt_checked, admit_relay_item_if_active,
    classify_replicated_snapshot_path, export_authoritative_state_snapshot_pages,
    is_immutable_state_path, is_peer_revoked, pool_connection_ids,
    promote_pending_removed_origin_withdrawals, publish_message_journal_relay_for_dest_checked,
    register_peer_session_stop, relocated_task_paths, resolve_employee_office, run_if_peer_active,
    strip_org_core_employee_refs_typed, task_id_for_work_path, ApprovedSatelliteCert,
    CallerAuthority, ConsistentStateSnapshot, CreateInvitationParams, CreateInvitationResult,
    Custody, DataRoots, DelegatedHireScope, EffectiveExecution, ExportedSnapshotPages,
    HqTlsIdentity, InvitationPollStatus, InvitationStatus, InvitationSummaryView,
    JoinRequestAccepted, JoinRequestParams, Office, OfficePermitSpec, OrgDeltaPayload,
    PeerSessionGuard, PendingMessageJournalBatch, PendingMessageJournalEntry, RelayAdmission,
    RelayedAskAnswer, RelayedAskWithdrawal, RelayedMessageOutcome, RelayedRecipientWake,
    ReplicatedFileBatch, SatelliteFederationConfig, SatelliteProvisionSpec, SatelliteReEnrollSpec,
    SatelliteRemovalResult, SatelliteTlsIdentity, SnapshotExportProgress, SnapshotPathClass,
    LOCK_WAIT,
};
#[cfg(any(test, feature = "testkit"))]
pub use office::{TestOffice, TestSatellite};
