//! Thin [`SandboxRunner`] & [`SandboxPlan`] confinement seam and [`LocalOsSandbox`] adapter
//! (`TASK-233`, `TASK-256`).
//!
//! Isolates all host-OS confinement planning (such as Linux `bwrap` directory pre-creation,
//! absent-path deny pruning, and post-launch sibling isolation) inside one designated adapter
//! module, keeping session launch, spec building, installation, wake draining, and the session
//! I/O pump free of concrete OS sandbox primitives.

mod bwrap_isolation;
mod bwrap_pruning;
mod mcp;
mod outer_bwrap;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use org_agent_runtime::{
    LaunchContext, LaunchPlan, McpServerName, RuntimeHostProfile, SessionSpec,
};
use org_office::Office;
use org_platform::confinement::OuterSandboxConfig;
use org_proto::{ApiError, ErrorCode};

use bwrap_isolation::{
    enforce_bwrap_sibling_isolation, ensure_bwrap_deny_dirs_with,
    has_unmasked_bwrap_sibling_in_office,
};
use bwrap_pruning::{apply_linux_bwrap_pruning, is_linux_bwrap_sandbox};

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

#[derive(Debug, Clone, PartialEq, Eq)]
enum TaskBinding {
    Untracked,
    Tracked(Option<PathBuf>),
}

/// Opaque confinement plan produced by [`SandboxRunner::prepare_launch`] and carried across
/// session launch, live handles, and staleness checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPlan {
    mode: SandboxConfinementMode,
    task_binding: TaskBinding,
    masked_siblings: Option<BTreeSet<String>>,
    office_masks_digest: Option<String>,
    worktree_sandbox_digest: Option<String>,
    prune_absent_denies: bool,
    narrow_policy_on_prune: bool,
    outer_bwrap: bool,
}

impl SandboxPlan {
    fn new(
        mode: SandboxConfinementMode,
        masked_siblings: Option<BTreeSet<String>>,
        prune_absent_denies: bool,
    ) -> Self {
        Self {
            mode,
            task_binding: TaskBinding::Untracked,
            masked_siblings,
            office_masks_digest: None,
            worktree_sandbox_digest: None,
            prune_absent_denies,
            narrow_policy_on_prune: prune_absent_denies,
            outer_bwrap: false,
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

    pub(crate) fn bind_task_worktree(&mut self, worktree: Option<PathBuf>) {
        self.task_binding = TaskBinding::Tracked(worktree);
    }

    /// A reused process still has its launch-time tools and skill paths. A failed
    /// lookup or a different task root requires a fresh session before sending a turn.
    pub(crate) fn task_binding_stale(
        &self,
        office: &Office,
        employee_id: &str,
        task_ref: Option<&str>,
    ) -> bool {
        match &self.task_binding {
            TaskBinding::Untracked => false,
            TaskBinding::Tracked(bound) => {
                !super::mcp_tools::active_task_worktree(office, employee_id, task_ref)
                    .is_ok_and(|current| &current == bound)
            }
        }
    }

    /// Sets whether [`SandboxRunner::adapt_session_spec`] should prune absent deny paths.
    pub fn with_prune_absent_denies(mut self, prune: bool) -> Self {
        self.prune_absent_denies = prune;
        self
    }

    /// Sets whether pruning absent deny paths also clears `spec.policy.allow` and downgrades
    /// `AcceptEdits -> Ask` (fail-closed default: `true` for `LinuxBwrap`).
    pub fn with_narrow_policy_on_prune(mut self, narrow: bool) -> Self {
        self.narrow_policy_on_prune = narrow;
        self
    }

    /// Sets whether the office wraps the runtime executable in an outer OS sandbox (`T-A681`).
    pub fn with_outer_sandbox(mut self, enabled: bool) -> Self {
        self.outer_bwrap = enabled;
        self
    }

    /// Selected confinement mode.
    pub const fn mode(&self) -> SandboxConfinementMode {
        self.mode
    }

    /// Whether the office wraps the runtime process itself in an outer OS sandbox.
    pub const fn uses_outer_sandbox(&self) -> bool {
        self.outer_bwrap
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

    /// Whether pruning absent deny paths narrows `policy.allow` and `AcceptEdits -> Ask`.
    pub const fn narrows_policy_on_prune(&self) -> bool {
        self.narrow_policy_on_prune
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
    /// Whether this runner can plan confined host-launched stdio tools.
    fn supports_mcp_confinement(&self) -> bool {
        false
    }

    /// Rewrites host-launched MCP commands after affinity hashing. Unknown runners omit them.
    fn confine_mcp_servers(
        &self,
        spec: &mut SessionSpec,
        _cwds: &BTreeMap<McpServerName, PathBuf>,
        _worktree: Option<&Path>,
    ) -> Result<(), ApiError> {
        spec.mcp_servers.clear();
        Ok(())
    }

    /// Selects confinement mode, prepares required OS confinement state (such as `0700` deny
    /// directories), and returns an opaque [`SandboxPlan`] for this launch.
    fn prepare_launch(&self, ctx: &SandboxPrepareContext<'_>) -> Result<SandboxPlan, ApiError>;

    /// Applies confinement-specific adjustments (such as absent-path deny pruning) to `spec`.
    fn adapt_session_spec(&self, plan: &SandboxPlan, spec: &mut SessionSpec);

    /// Optionally builds an outer OS-confinement wrapper (`OuterSandboxConfig`) for `launch` and
    /// strips any superseded vendor sandbox flag from `launch.args` (`T-A681`).
    #[expect(
        clippy::too_many_arguments,
        reason = "outer sandbox planning combines confinement plan, host profile, session spec, launch context, private home, host-auth flag, and launch plan"
    )]
    fn plan_outer_sandbox(
        &self,
        _plan: &SandboxPlan,
        _host_profile: RuntimeHostProfile,
        _spec: &SessionSpec,
        _ctx: &LaunchContext,
        _agent_home: &Path,
        _allow_host_auth: bool,
        _launch: &mut LaunchPlan,
    ) -> Result<Option<OuterSandboxConfig>, ApiError> {
        Ok(None)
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
    fn supports_mcp_confinement(&self) -> bool {
        org_platform::confinement::mcp_wrapper_available()
    }

    fn confine_mcp_servers(
        &self,
        spec: &mut SessionSpec,
        cwds: &BTreeMap<McpServerName, PathBuf>,
        worktree: Option<&Path>,
    ) -> Result<(), ApiError> {
        mcp::confine(spec, cwds, worktree)
    }

    fn prepare_launch(&self, ctx: &SandboxPrepareContext<'_>) -> Result<SandboxPlan, ApiError> {
        if !ctx.sandbox_enabled {
            return Ok(SandboxPlan::unsandboxed());
        }
        let uses_outer_sandbox = ctx.host_profile.uses_outer_os_sandbox
            && org_platform::confinement::outer_sandbox_supported();
        let (plan, track_absent) = if is_linux_bwrap_sandbox(ctx.sandbox_enabled, ctx.host_profile)
        {
            let masked = ensure_bwrap_deny_dirs_with(
                ctx.office,
                ctx.office_socket,
                ctx.agent_os_state_roots,
                ctx.employee_id,
            )?;
            let plan = SandboxPlan::linux_bwrap(masked)
                .with_narrow_policy_on_prune(!ctx.host_profile.keeps_allow_on_mount_mask_prune)
                .with_outer_sandbox(uses_outer_sandbox);
            (plan, true)
        } else {
            (
                SandboxPlan::host_native().with_outer_sandbox(uses_outer_sandbox),
                false,
            )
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
        Ok(plan
            .with_office_masks_digest(Some(digest))
            .with_worktree_sandbox_digest(Some(wt_digest)))
    }

    fn adapt_session_spec(&self, plan: &SandboxPlan, spec: &mut SessionSpec) {
        if plan.prunes_absent_denies() {
            apply_linux_bwrap_pruning(spec, plan.narrows_policy_on_prune());
        }
    }

    fn plan_outer_sandbox(
        &self,
        plan: &SandboxPlan,
        host_profile: RuntimeHostProfile,
        spec: &SessionSpec,
        ctx: &LaunchContext,
        agent_home: &Path,
        allow_host_auth: bool,
        launch: &mut LaunchPlan,
    ) -> Result<Option<OuterSandboxConfig>, ApiError> {
        if !plan.uses_outer_sandbox() {
            return Ok(None);
        }
        if !org_platform::confinement::outer_sandbox_available() {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "outer OS sandbox (/usr/bin/bwrap) is required to sandbox this runtime on Linux",
            ));
        }
        outer_bwrap::plan(host_profile, spec, ctx, agent_home, allow_host_auth, launch).map(Some)
    }

    fn verify_before_spawn(
        &self,
        ctx: &SandboxVerifyContext<'_>,
        plan: &SandboxPlan,
    ) -> Result<(), ApiError> {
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
    }

    fn enforce_sibling_isolation(
        &self,
        mgr: &SessionManager,
        starting_emp_id: &str,
    ) -> Result<(), ApiError> {
        enforce_bwrap_sibling_isolation(mgr, starting_emp_id)
    }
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
