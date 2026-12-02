//! Thin [`SandboxRunner`] & [`SandboxPlan`] confinement seam and [`LocalOsSandbox`] adapter
//! (`TASK-233`, `TASK-256`).
//!
//! Isolates all host-OS confinement planning (such as Linux `bwrap` directory pre-creation,
//! absent-path deny pruning, and post-launch sibling isolation) inside one designated adapter
//! module, keeping session launch, spec building, installation, wake draining, and the session
//! I/O pump free of concrete OS sandbox primitives.

mod bwrap_isolation;
mod bwrap_pruning;
mod deny_coverage;
mod git_anchor;
mod linked_git;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use org_agent_runtime::{
    LaunchContext, RuntimeHostProfile, SessionSpec, SpecPath, VerifiedSystemRunAlias,
};
use org_office::Office;
use org_proto::{ApiError, ErrorCode};

use bwrap_isolation::{
    enforce_bwrap_sibling_isolation, ensure_bwrap_deny_dirs_with,
    has_unmasked_bwrap_sibling_in_office,
};
use bwrap_pruning::{apply_linux_claude_bwrap_pruning, is_linux_bwrap_sandbox};
use deny_coverage::ReadDenyCoverage;

use super::office_masks::OfficeMasks;
use super::SessionManager;

#[cfg(test)]
pub(crate) use bwrap_isolation::{
    enforce_bwrap_sibling_isolation as enforce_bwrap_sibling_isolation_for_test,
    ensure_bwrap_deny_dirs,
};
#[cfg(test)]
pub(crate) use bwrap_pruning::{
    apply_linux_claude_bwrap_pruning as apply_linux_claude_bwrap_pruning_for_test,
    pattern_exists_for_bwrap, prune_nonexistent_bwrap_denies,
};

/// Confinement mode selected by a [`SandboxRunner`] for a session launch.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxConfinementMode {
    /// Session runs without OS sandbox confinement (`sandbox_enabled == false`).
    Unsandboxed,
    /// Native host-OS confinement provided directly by the platform/runtime without bwrap
    /// mount-mask pre-creation or absent-deny pruning.
    HostNative,
    /// Linux `bwrap` directory-mask confinement requiring pre-created `0700` deny directories,
    /// absent-path pruning, and post-launch sibling staleness checks (`TASK-144`, `TASK-166`).
    LinuxBwrap,
}

/// Opaque confinement plan produced by [`SandboxRunner::prepare_launch`] and carried across
/// session launch, live handles, and staleness checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPlan {
    mode: SandboxConfinementMode,
    masked_siblings: Option<BTreeSet<String>>,
    office_masks_digest: Option<String>,
    worktree_sandbox_digest: Option<String>,
    prune_absent_denies: bool,
    uses_verified_filesystem_facts: bool,
    system_run_alias: Option<VerifiedSystemRunAlias>,
    read_deny_coverage: ReadDenyCoverage,
    linked_git: Option<linked_git::LinkedGit>,
}

impl SandboxPlan {
    fn new(
        mode: SandboxConfinementMode,
        masked_siblings: Option<BTreeSet<String>>,
        prune_absent_denies: bool,
    ) -> Self {
        Self {
            mode,
            masked_siblings,
            office_masks_digest: None,
            worktree_sandbox_digest: None,
            prune_absent_denies,
            uses_verified_filesystem_facts: false,
            system_run_alias: None,
            read_deny_coverage: ReadDenyCoverage::default(),
            linked_git: None,
        }
    }

    pub fn unsandboxed() -> Self {
        Self::new(SandboxConfinementMode::Unsandboxed, None, false)
    }

    pub fn host_native() -> Self {
        Self::new(SandboxConfinementMode::HostNative, None, false)
    }

    pub fn linux_bwrap(masked_siblings: BTreeSet<String>) -> Self {
        Self::new(
            SandboxConfinementMode::LinuxBwrap,
            Some(masked_siblings),
            true,
        )
    }

    /// Attaches a masked sibling snapshot to this plan (for custom [`SandboxRunner`] adapters).
    pub fn with_masked_siblings(mut self, masked_siblings: Option<BTreeSet<String>>) -> Self {
        self.masked_siblings = masked_siblings;
        self
    }

    /// Attaches a launch-time office-masks topology digest (`TASK-245`) so warm-session reuse
    /// detects co-hosted sibling organizations or satellites created after launch.
    pub fn with_office_masks_digest(mut self, digest: Option<String>) -> Self {
        self.office_masks_digest = digest;
        self
    }

    /// Attaches a launch-time worktree & bare-cache sandbox digest (`TASK-160`) so warm-session
    /// reuse detects newly prepared self/peer worktrees or newly cloned repositories on BOTH
    /// mount-mask (`LinuxBwrap`) and native (`HostNative`) sandboxes, regardless of whether a
    /// provider connection pool is configured.
    pub fn with_worktree_sandbox_digest(mut self, digest: Option<String>) -> Self {
        self.worktree_sandbox_digest = digest;
        self
    }

    /// Sets whether [`SandboxRunner::adapt_session_spec`] should prune absent deny paths.
    pub fn with_prune_absent_denies(mut self, prune: bool) -> Self {
        self.prune_absent_denies = prune;
        self
    }

    /// Selected confinement mode.
    pub const fn mode(&self) -> SandboxConfinementMode {
        self.mode
    }

    /// Masked sibling employee IDs captured at launch preparation, when mount-mask tracking applies.
    pub fn masked_siblings(&self) -> Option<&BTreeSet<String>> {
        self.masked_siblings.as_ref()
    }

    /// Launch-time office-masks topology digest, when tracked for warm-session staleness checks.
    pub fn office_masks_digest(&self) -> Option<&str> {
        self.office_masks_digest.as_deref()
    }

    /// Launch-time worktree & bare-cache sandbox digest, when tracked for warm-session staleness.
    pub fn worktree_sandbox_digest(&self) -> Option<&str> {
        self.worktree_sandbox_digest.as_deref()
    }

    /// Whether absent concrete deny paths should be pruned when adapting a session spec.
    pub const fn prunes_absent_denies(&self) -> bool {
        self.prune_absent_denies
    }

    /// Pure in-memory check: returns `true` when this plan tracks masked siblings and any sibling
    /// in `other_employees` (other than `self_employee_id`) is not masked.
    pub fn has_unmasked_sibling<'a>(
        &self,
        self_employee_id: &str,
        other_employees: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let Some(masked) = self.masked_siblings.as_ref() else {
            return false;
        };
        other_employees
            .into_iter()
            .any(|other| other != self_employee_id && !masked.contains(other))
    }
}

/// Inputs supplied to [`SandboxRunner::prepare_launch`].
pub struct SandboxPrepareContext<'a> {
    pub office: &'a Office,
    pub office_socket: &'a Path,
    pub agent_os_state_roots: &'a [PathBuf],
    pub employee_id: &'a str,
    pub sandbox_enabled: bool,
    pub host_profile: RuntimeHostProfile,
}

/// Inputs supplied to [`SandboxRunner::verify_before_spawn`].
pub struct SandboxVerifyContext<'a> {
    pub office: &'a Office,
    pub employee_id: &'a str,
    /// Snapshot of currently live or starting employee IDs in the session registry.
    pub active_employees: &'a [String],
}

/// Consumer-oriented confinement seam isolating OS-local sandbox planning and lifecycle checks
/// (`TASK-233`).
pub trait SandboxRunner: Send + Sync {
    /// Selects confinement mode, prepares required OS confinement state (such as `0700` deny
    /// directories), and returns an opaque [`SandboxPlan`] for this launch.
    fn prepare_launch(&self, ctx: &SandboxPrepareContext<'_>) -> Result<SandboxPlan, ApiError>;

    /// Applies confinement-specific adjustments (such as absent-path deny pruning) to `spec`.
    fn adapt_session_spec(&self, plan: &SandboxPlan, spec: &mut SessionSpec);

    /// Collects filesystem facts for a direct local launch after its writable paths are known.
    fn prepare_launch_context(
        &self,
        _plan: &mut SandboxPlan,
        _spec: &SessionSpec,
        _context: &mut LaunchContext,
        _managed_home: &Path,
        _office: &Office,
        _employee_id: &str,
    ) -> Result<(), ApiError> {
        Ok(())
    }

    /// Runs fail-closed confinement verification right before spawning a child or pump thread.
    fn verify_before_spawn(
        &self,
        ctx: &SandboxVerifyContext<'_>,
        plan: &SandboxPlan,
    ) -> Result<(), ApiError>;

    /// Returns `true` when `plan` is stale for `employee_id` in `office` and the warm handle must
    /// be recycled before serving another turn.
    fn is_plan_stale(&self, office: &Office, employee_id: &str, plan: &SandboxPlan) -> bool;

    /// Ensures no live or starting sibling session can observe `starting_emp_id`'s newly prepared
    /// workspace or binding artifacts before launch proceeds.
    fn enforce_sibling_isolation(
        &self,
        mgr: &SessionManager,
        starting_emp_id: &str,
    ) -> Result<(), ApiError>;
}

/// Default local-OS [`SandboxRunner`] implementing host-native confinement and Linux `bwrap`
/// directory-mask isolation (`TASK-144`, `TASK-163`, `TASK-166`).
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalOsSandbox;

impl SandboxRunner for LocalOsSandbox {
    fn prepare_launch(&self, ctx: &SandboxPrepareContext<'_>) -> Result<SandboxPlan, ApiError> {
        if !ctx.sandbox_enabled {
            return Ok(SandboxPlan::unsandboxed());
        }
        let (mut plan, track_absent) =
            if is_linux_bwrap_sandbox(ctx.sandbox_enabled, ctx.host_profile) {
                let masked = ensure_bwrap_deny_dirs_with(
                    ctx.office,
                    ctx.office_socket,
                    ctx.agent_os_state_roots,
                    ctx.employee_id,
                )?;
                (SandboxPlan::linux_bwrap(masked), true)
            } else {
                (SandboxPlan::host_native(), false)
            };
        let digest = OfficeMasks::of(ctx.office)
            .topology_digest(track_absent)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::StorageError,
                    "could not compute sandbox office mask topology",
                )
            })?;
        let wt_digest = crate::router::compute_worktree_sandbox_digest(ctx.office, ctx.employee_id);
        if wt_digest == "err" {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "could not compute worktree sandbox topology",
            ));
        }
        plan.uses_verified_filesystem_facts = ctx.host_profile.uses_verified_filesystem_facts;
        Ok(plan
            .with_office_masks_digest(Some(digest))
            .with_worktree_sandbox_digest(Some(wt_digest)))
    }

    fn adapt_session_spec(&self, plan: &SandboxPlan, spec: &mut SessionSpec) {
        if plan.prunes_absent_denies() {
            apply_linux_claude_bwrap_pruning(spec);
        }
    }

    fn prepare_launch_context(
        &self,
        plan: &mut SandboxPlan,
        spec: &SessionSpec,
        context: &mut LaunchContext,
        managed_home: &Path,
        office: &Office,
        employee_id: &str,
    ) -> Result<(), ApiError> {
        if !plan.uses_verified_filesystem_facts || !spec.sandbox.enabled {
            return Ok(());
        }
        let roots = spec
            .sandbox
            .writable_roots
            .iter()
            .chain([&spec.workspace, &context.tmpdir])
            .cloned()
            .collect();
        if !org_platform::confinement::unix_socket_path_filter_supported() {
            git_anchor::prepare(
                managed_home,
                Path::new(spec.workspace.as_str()),
                Path::new(context.runtime_dir.as_str()),
            )?;
            let office_id = &office.info().office_id;
            let linked = linked_git::capture(
                office.runtime_root(),
                office_id,
                employee_id,
                &spec.workspace,
            );
            context.verified_worktree_hooks = linked
                .as_ref()
                .and_then(linked_git::LinkedGit::verified_hooks);
            plan.linked_git = linked;
            let coverage = deny_coverage::capture(&spec.sandbox.deny_read, &roots);
            context.verified_read_deny_coverage = coverage.launch_facts();
            plan.read_deny_coverage = coverage;
        }
        let proof = verify_system_run_alias(&roots)
            .then(|| VerifiedSystemRunAlias::from_verified_writable_roots(roots));
        context.verified_system_run_alias = proof.clone();
        plan.system_run_alias = proof;
        Ok(())
    }

    fn verify_before_spawn(
        &self,
        ctx: &SandboxVerifyContext<'_>,
        plan: &SandboxPlan,
    ) -> Result<(), ApiError> {
        if is_system_run_alias_stale(plan) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "system run alias changed while preparing launch; retry launch",
            ));
        }
        if plan
            .linked_git
            .as_ref()
            .is_some_and(|linked| !linked.is_current())
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "registered worktree Git links changed while preparing launch; retry launch",
            ));
        }
        if deny_coverage::is_stale(&plan.read_deny_coverage) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "covered sandbox deny paths changed while preparing launch; retry launch",
            ));
        }
        if plan.masked_siblings().is_none()
            && plan.office_masks_digest().is_none()
            && plan.worktree_sandbox_digest().is_none()
        {
            return Ok(());
        }
        let sibling_raced = plan.has_unmasked_sibling(
            ctx.employee_id,
            ctx.active_employees.iter().map(String::as_str),
        ) || plan.masked_siblings().is_some_and(|masked| {
            has_unmasked_bwrap_sibling_in_office(ctx.office, ctx.employee_id, masked)
        });
        if sibling_raced {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "a newly hired or starting sibling agent is not masked in this sandbox; retry launch",
            ));
        }
        if is_office_masks_digest_stale(ctx.office, plan) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "co-hosted office sandbox topology changed while preparing launch; retry launch",
            ));
        }
        if is_worktree_sandbox_digest_stale(ctx.office, ctx.employee_id, plan) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "worktree or repository sandbox topology changed while preparing launch; retry launch",
            ));
        }
        Ok(())
    }

    fn is_plan_stale(&self, office: &Office, employee_id: &str, plan: &SandboxPlan) -> bool {
        plan.masked_siblings()
            .is_some_and(|masked| has_unmasked_bwrap_sibling_in_office(office, employee_id, masked))
            || is_office_masks_digest_stale(office, plan)
            || is_worktree_sandbox_digest_stale(office, employee_id, plan)
            || is_system_run_alias_stale(plan)
            || deny_coverage::is_stale(&plan.read_deny_coverage)
            || plan
                .linked_git
                .as_ref()
                .is_some_and(|linked| !linked.is_current())
    }

    fn enforce_sibling_isolation(
        &self,
        mgr: &SessionManager,
        starting_emp_id: &str,
    ) -> Result<(), ApiError> {
        enforce_bwrap_sibling_isolation(mgr, starting_emp_id)
    }
}

fn verify_system_run_alias(writable_roots: &BTreeSet<SpecPath>) -> bool {
    let paths: Vec<_> = writable_roots
        .iter()
        .map(|root| Path::new(root.as_str()))
        .collect();
    org_platform::fs::system_run_alias_is_read_only(&paths)
}

fn is_system_run_alias_stale(plan: &SandboxPlan) -> bool {
    plan.system_run_alias
        .as_ref()
        .is_some_and(|proof| !verify_system_run_alias(proof.writable_roots()))
}

fn is_worktree_sandbox_digest_stale(
    office: &Office,
    employee_id: &str,
    plan: &SandboxPlan,
) -> bool {
    let Some(expected) = plan.worktree_sandbox_digest() else {
        return false;
    };
    if expected == "err" {
        return true;
    }
    let current = crate::router::compute_worktree_sandbox_digest(office, employee_id);
    current == "err" || current != expected
}

fn is_office_masks_digest_stale(office: &Office, plan: &SandboxPlan) -> bool {
    let Some(expected) = plan.office_masks_digest() else {
        return false;
    };
    let track_absent_static = plan.mode() == SandboxConfinementMode::LinuxBwrap;
    match OfficeMasks::of(office).topology_digest(track_absent_static) {
        Some(current) => current != expected,
        None => true, // Fail closed on unexpected filesystem I/O error.
    }
}
