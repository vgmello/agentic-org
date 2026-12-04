//! Linux Claude `bwrap` directory pre-creation and cross-agent sibling isolation (`TASK-144`,
//! `TASK-163`, `TASK-166`).
//!
//! Kept inside the `sandbox_runner` local confinement adapter so all `bwrap` deny-dir setup,
//! team-tree pre-creation, stale-handle teardown, and pre-spawn sibling verification flow through
//! one single choke-point; teardown itself goes through [`super::super::reap`].

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use org_office::Office;
use org_platform::fs::OwnerOnlyDir;
use org_proto::sessions::SessionState;
use org_proto::{ApiError, ErrorCode};

use super::super::environment::ensure_owner_only_dir;
use super::super::office_masks::OfficeMasks;
use super::super::reap::{reap_live_handle, ReapMode};
use super::super::sandbox_paths::{
    agent_dir_name, collect_sibling_agent_ids_in_office,
    resolve_employee_team_chain_and_ids_in_office, verified_active_worktree_dirs,
};
use super::super::sandbox_rules::collect_self_active_repos;
use super::super::{LiveSessionHandle, SessionManager, StartSlotGuard};

/// Pre-creates fixed `0700` sensitive office and sibling directories before launching a Linux
/// Claude `bwrap` sandbox so `bwrap` bind-mounts atomic directory masks without leaving unmasked
/// holes or creating 0-byte `0444` files (`TASK-144`, `TASK-166`). Fails closed on any filesystem
/// error (zero silent swallows). Never creates `<durable>/private` on satellites (`ARCH-02`).
pub(super) fn ensure_bwrap_deny_dirs_with(
    office: &Office,
    office_socket: &Path,
    agent_os_state_roots: &[PathBuf],
    employee_id: &str,
) -> Result<BTreeSet<String>, ApiError> {
    let durable = office.durable_root();
    let office_id = &office.info().office_id;
    let office_local = durable.join("local").join("offices").join(office_id);
    let runtime_root = office.runtime_root();
    let office_rt = runtime_root.join(office_id);
    // Every durable family (`private` HQ-only, `ARCH-02`), every companion store folder (a
    // one-file store such as `hq-owner.v1.json` is masked only where it exists) and the
    // restore backups beside the data roots (`TASK-203`).
    for dir in OfficeMasks::of(office).pre_created() {
        ensure_owner_only_dir(dir)?;
    }
    ensure_owner_only_dir(&office.folder().join("git-credentials"))?;
    ensure_owner_only_dir(&office_local.join("agents"))?;
    for dir in [
        office_rt.join("protected"),
        office_rt.join("git-home"),
        runtime_root.join("snapshot-import"),
        runtime_root.join("snapshot-export"),
    ] {
        ensure_owner_only_dir(&dir)?;
    }
    // `agent-os` external sign-in state (`TASK-137`): masked even before the first
    // `agent-os login` creates it, so a key written mid-session never appears unmasked.
    for root in agent_os_state_roots {
        ensure_owner_only_dir(root)?;
    }
    ensure_bwrap_repo_dirs(office, &office_rt, office_id, employee_id)?;
    ensure_bwrap_sibling_dirs(
        office,
        office_socket,
        &office_local,
        &office_rt,
        office_id,
        employee_id,
    )
}

#[cfg(test)]
pub(crate) fn ensure_bwrap_deny_dirs(
    mgr: &SessionManager,
    employee_id: &str,
) -> Result<BTreeSet<String>, ApiError> {
    ensure_bwrap_deny_dirs_with(
        &mgr.office,
        &mgr.config.office_socket,
        &mgr.config.agent_os_state_roots,
        employee_id,
    )
}

fn ensure_bwrap_repo_dirs(
    office: &Office,
    office_rt: &Path,
    office_id: &str,
    employee_id: &str,
) -> Result<(), ApiError> {
    let repos_root = office_rt.join("repositories");
    let self_repos = org_office::git::OfficeGitState::load(office.runtime_root(), office_id)
        .ok()
        .map(|gs| collect_self_active_repos(&gs, employee_id))
        .unwrap_or_default();
    if self_repos.is_empty() {
        return ensure_owner_only_dir(&repos_root);
    }
    for wt_dir in verified_active_worktree_dirs(office, employee_id, false) {
        ensure_bwrap_worktree_git_guards(&wt_dir.join(".git"))?;
    }
    Ok(())
}

/// Pre-creates `<wt>/.git/{hooks,info,objects/info,refs/replace}` descriptor-pinned (`O_NOFOLLOW`)
/// so Linux `bwrap` bind-mounts all four guard directories read-only without ever touching the
/// shared bare cache or following an agent-planted symlink inside `.git`.
fn ensure_bwrap_worktree_git_guards(dot_git: &Path) -> Result<(), ApiError> {
    let uid = org_platform::fs::effective_uid().map_err(|e| {
        ApiError::new(
            ErrorCode::StorageError,
            format!("could not determine effective uid for bwrap git guards: {e}"),
        )
    })?;
    ensure_owner_only_dir(dot_git)?;
    let git_root = OwnerOnlyDir::open(dot_git, uid).map_err(|e| {
        ApiError::new(
            ErrorCode::StorageError,
            format!("worktree .git failed owner-only verification: {e}"),
        )
    })?;
    let map_err = |e: std::io::Error| {
        ApiError::new(
            ErrorCode::StorageError,
            format!("could not prepare bwrap worktree .git guard directory: {e}"),
        )
    };
    let _ = git_root
        .open_or_create_child(OsStr::new("hooks"), uid)
        .map_err(map_err)?;
    let _ = git_root
        .open_or_create_child(OsStr::new("info"), uid)
        .map_err(map_err)?;
    let objects = git_root
        .open_or_create_child(OsStr::new("objects"), uid)
        .map_err(map_err)?;
    let _ = objects
        .open_or_create_child(OsStr::new("info"), uid)
        .map_err(map_err)?;
    let refs = git_root
        .open_or_create_child(OsStr::new("refs"), uid)
        .map_err(map_err)?;
    let _ = refs
        .open_or_create_child(OsStr::new("replace"), uid)
        .map_err(map_err)?;
    Ok(())
}

fn ensure_bwrap_sibling_dirs(
    office: &Office,
    office_socket: &Path,
    office_local: &Path,
    office_rt: &Path,
    office_id: &str,
    employee_id: &str,
) -> Result<BTreeSet<String>, ApiError> {
    let agents_root = office_local.join("agents");
    ensure_mcp_json_placeholder(&agents_root)?;
    let sibling_ids = collect_sibling_agent_ids_in_office(office, &agents_root, Some(employee_id));
    for other in &sibling_ids {
        ensure_owner_only_dir(&agents_root.join(other))?;
    }
    if let Some(runtime) =
        crate::host_auth::office_runtime_dir(office_socket).filter(|p| p.is_dir())
    {
        let short_root = runtime.join("t");
        ensure_owner_only_dir(&short_root)?;
        let own_slug = crate::host_auth::agent_tmpdir_slug(office_id, employee_id);
        for other in &sibling_ids {
            let slug = crate::host_auth::agent_tmpdir_slug(office_id, other);
            if slug != own_slug {
                ensure_owner_only_dir(&short_root.join(slug))?;
            }
        }
    }
    ensure_bwrap_team_dirs(office, office_rt, employee_id, &sibling_ids)?;
    Ok(sibling_ids)
}

/// Claude Code write-protects `.mcp.json` in every ancestor of its working directory, so
/// `agents/` gets one. `bwrap` leaves an empty file there that a later call needs as a mount
/// source; a stable private directory keeps that source present (TASK-333.73).
fn ensure_mcp_json_placeholder(agents_root: &Path) -> Result<(), ApiError> {
    let path = agents_root.join(".mcp.json");
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 0) {
        std::fs::remove_file(&path).map_err(|e| {
            ApiError::new(
                ErrorCode::StorageError,
                format!("could not replace {}: {e}", path.display()),
            )
        })?;
    }
    ensure_owner_only_dir(&path)
}

fn ensure_bwrap_team_dirs(
    office: &Office,
    office_rt: &Path,
    employee_id: &str,
    sibling_ids: &BTreeSet<String>,
) -> Result<(), ApiError> {
    let Some((chain, all_team_ids)) =
        resolve_employee_team_chain_and_ids_in_office(office, employee_id)
    else {
        return ensure_owner_only_dir(&office_rt.join("teams"));
    };
    let mut cursor = office_rt.to_path_buf();
    for (idx, team_id) in chain.iter().enumerate() {
        let teams_dir = cursor.join("teams");
        for other_team_id in &all_team_ids {
            if other_team_id != team_id {
                ensure_owner_only_dir(&teams_dir.join(other_team_id))?;
            }
        }
        cursor = teams_dir.join(team_id);
        if idx + 1 < chain.len() {
            ensure_owner_only_dir(&cursor.join("agents"))?;
        }
    }
    ensure_owner_only_dir(&cursor.join("teams"))?;
    let rt_agents_dir = cursor.join("agents");
    ensure_owner_only_dir(&rt_agents_dir)?;
    for other in sibling_ids {
        ensure_owner_only_dir(&rt_agents_dir.join(other))?;
    }
    Ok(())
}

/// Returns `true` when any enrolled employee or on-disk agent directory other than
/// `self_employee_id` is absent from `masked`.
pub(super) fn has_unmasked_bwrap_sibling_in_office(
    office: &Office,
    self_employee_id: &str,
    masked: &BTreeSet<String>,
) -> bool {
    let office_id = &office.info().office_id;
    let agents_root = office
        .durable_root()
        .join("local")
        .join("offices")
        .join(office_id)
        .join("agents");
    match std::fs::read_dir(&agents_root) {
        Ok(entries) => {
            for entry in entries {
                // Fail closed on a per-entry readdir or file-type I/O error.
                let Ok(name) = entry.and_then(|e| agent_dir_name(&e)) else {
                    return true;
                };
                if name.is_some_and(|n| n != self_employee_id && !masked.contains(&n)) {
                    return true;
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true, // Fail closed on unexpected I/O error reading sibling agent dir.
    }
    let Ok(employees) = office.list_employees() else {
        return true; // Fail closed on unexpected DB/store error listing enrolled employees.
    };
    for emp in employees {
        let id = emp.id.as_str();
        if id != self_employee_id && !masked.contains(id) {
            return true;
        }
    }
    false
}

struct StaleBwrapBatch<'a> {
    handles: Vec<(String, LiveSessionHandle)>,
    guards: Vec<StartSlotGuard<'a>>,
}

fn collect_stale_bwrap_siblings<'a>(
    mgr: &'a SessionManager,
    starting_emp_id: &str,
) -> Result<StaleBwrapBatch<'a>, ApiError> {
    let mut reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(other) = reg
        .starting
        .iter()
        .find(|id| id.as_str() != starting_emp_id)
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "cannot start `{starting_emp_id}` while sibling `{other}` is starting; retry shortly"
            ),
        ));
    }
    let mut stale_idle_ids = Vec::new();
    for (other_id, handle) in &reg.live {
        if other_id == starting_emp_id {
            continue;
        }
        let Some(masked) = handle.sandbox_plan.masked_siblings() else {
            continue;
        };
        if masked.contains(starting_emp_id) {
            continue;
        }
        let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        if st.recovery_required
            || matches!(
                st.state,
                SessionState::Starting
                    | SessionState::Running
                    | SessionState::WaitingApproval
                    | SessionState::RecoveryRequired
            )
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                format!(
                    "cannot start `{starting_emp_id}` while active or unrecovered sandboxed session `{other_id}` does not isolate it; wait for its turn to finish or resolve `{other_id}` first"
                ),
            ));
        }
        stale_idle_ids.push(other_id.clone());
    }
    let mut removed = Vec::with_capacity(stale_idle_ids.len());
    let mut guards = Vec::with_capacity(stale_idle_ids.len());
    for id in stale_idle_ids {
        if let Some(handle) = reg.live.remove(&id) {
            reg.starting.insert(id.clone());
            guards.push(StartSlotGuard::new(&mgr.registry, id.clone()));
            removed.push((id, handle));
        }
    }
    Ok(StaleBwrapBatch {
        handles: removed,
        guards,
    })
}

fn reap_stale_bwrap_handle(
    mgr: &SessionManager,
    starting_emp_id: &str,
    other_id: String,
    handle: LiveSessionHandle,
) -> Result<(), ApiError> {
    reap_live_handle(
        mgr,
        &other_id,
        handle,
        Some("sandbox_isolation_refresh"),
        ReapMode::FailClosedRestore {
            conflict_message: format!(
                "could not verify teardown of stale sandboxed session `{other_id}` before starting `{starting_emp_id}`; resolve recovery on `{other_id}` first"
            ),
        },
    )?;
    Ok(())
}

/// Ensures no live or starting Linux `bwrap` session started before `starting_emp_id` existed
/// can read `starting_emp_id`'s newly created directory or `session-binding-*.v1` token
/// (`TASK-166`). Stale non-working `bwrap` siblings are guarded in `reg.starting`, stopped,
/// revoked, reaped, and permit-cleaned before launch proceeds; any stale actively-working,
/// unrecovered (`RecoveryRequired`), failed-reap, or concurrently-starting sibling fails launch
/// closed with `Conflict`.
pub(crate) fn enforce_bwrap_sibling_isolation(
    mgr: &SessionManager,
    starting_emp_id: &str,
) -> Result<(), ApiError> {
    let batch = collect_stale_bwrap_siblings(mgr, starting_emp_id)?;
    let mut first_err: Option<ApiError> = None;
    for (other_id, handle) in batch.handles {
        if let Err(err) = reap_stale_bwrap_handle(mgr, starting_emp_id, other_id, handle) {
            first_err.get_or_insert(err);
        }
    }
    drop(batch.guards);
    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(())
}
