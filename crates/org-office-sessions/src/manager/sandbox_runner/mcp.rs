//! MCP children are host processes. Start them in an empty mount namespace with a
//! read-only toolchain and task tree. A host path outside these mounts is absent even
//! when it first appears after the session starts.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use org_agent_runtime::{McpServerName, SessionSpec, SpecPath};
use org_proto::{ApiError, ErrorCode};

pub(super) fn confine(
    spec: &mut SessionSpec,
    cwds: &BTreeMap<McpServerName, PathBuf>,
    worktree: Option<&Path>,
) -> Result<(), ApiError> {
    if spec.mcp_servers.is_empty() {
        return Ok(());
    }
    if !org_platform::confinement::mcp_wrapper_available() {
        spec.mcp_servers.clear();
        return Ok(());
    }
    let unavailable = || ApiError::new(ErrorCode::Unavailable, "cannot confine MCP server");
    let worker = resolve_worker_exe().ok_or_else(unavailable)?;
    let worker = SpecPath::new(&worker).map_err(|_| unavailable())?;
    let mounts = org_platform::confinement::mcp_tool_roots()
        .iter()
        .copied()
        .chain(["/dev/null", "/dev/urandom", "/dev/random"])
        .map(Path::new);
    // Refuse to expose even part of a denied tree. A wildcard can conservatively
    // cover everything below its first nonliteral component.
    for pattern in &spec.sandbox.deny_read {
        let mut prefix = PathBuf::new();
        for part in Path::new(pattern.as_str()).components() {
            if part.as_os_str().to_string_lossy().contains(['*', '?', '[']) {
                break;
            }
            prefix.push(part);
        }
        if mounts
            .clone()
            .chain(worktree)
            .any(|p| p.starts_with(&prefix) || prefix.starts_with(p))
        {
            spec.mcp_servers.clear();
            return Ok(());
        }
    }
    for (name, server) in &mut spec.mcp_servers {
        let cwd = cwds.get(name).ok_or_else(unavailable)?;
        let mut args = vec![
            "--confined-mcp".to_owned(),
            worktree
                .map(|tree| tree.to_str().ok_or_else(unavailable))
                .transpose()?
                .unwrap_or("")
                .to_owned(),
            cwd.to_str().ok_or_else(unavailable)?.to_owned(),
            server.command.as_str().to_owned(),
        ];
        args.append(&mut server.args);
        server.command = worker.clone();
        server.args = args;
    }
    Ok(())
}

/// Resolves the pinned on-disk `agentic-org-office` executable for `--confined-mcp`.
///
/// Prefers `current_exe()`, falling back to absolute `argv[0]` on GNU/Linux when the admitted
/// worker was executed from a sealed `/memfd:... (deleted)` image with its pinned path in
/// `argv[0]` (matching `RuntimeRegistry::resolve_helper_dir`).
fn resolve_worker_exe() -> Option<PathBuf> {
    let current_exe = std::env::current_exe().ok();
    let argv0 = std::env::args_os().next().map(PathBuf::from);
    resolve_worker_exe_from(current_exe.as_deref(), argv0.as_deref())
}

fn resolve_worker_exe_from(current_exe: Option<&Path>, argv0: Option<&Path>) -> Option<PathBuf> {
    let safe_abs = |candidate: Option<&Path>| {
        candidate
            .filter(|p| p.is_absolute())
            .and_then(org_platform::fs::resolve_safe_executable_file)
    };
    safe_abs(current_exe).or_else(|| safe_abs(argv0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[test]
    fn resolve_worker_exe_falls_back_to_pinned_argv0_when_current_exe_is_sealed_memfd() {
        let dir = tempfile::tempdir().expect("tempdir");
        let worker = dir.path().join("agentic-org-office");
        std::fs::write(&worker, "#!/bin/sh\n").expect("write stub worker");
        set_mode(&worker, 0o700);

        let memfd = PathBuf::from("/memfd:agentic-org-office (deleted)");
        let resolved = resolve_worker_exe_from(Some(&memfd), Some(&worker))
            .expect("absolute executable argv[0] should resolve when current_exe is memfd");
        assert_eq!(resolved, worker.canonicalize().expect("canonical worker"));
    }

    #[test]
    fn resolve_worker_exe_prefers_current_exe_and_rejects_relative_or_non_executable_argv0() {
        let dir = tempfile::tempdir().expect("tempdir");
        let disk_exe = dir.path().join("current-worker");
        std::fs::write(&disk_exe, "#!/bin/sh\n").expect("write current worker");
        set_mode(&disk_exe, 0o700);

        let alt_argv0 = dir.path().join("alt-worker");
        std::fs::write(&alt_argv0, "#!/bin/sh\n").expect("write alt worker");
        set_mode(&alt_argv0, 0o700);

        assert_eq!(
            resolve_worker_exe_from(Some(&disk_exe), Some(&alt_argv0)),
            Some(disk_exe.canonicalize().expect("canonical current"))
        );

        let memfd = PathBuf::from("/memfd:agentic-org-office (deleted)");
        assert_eq!(
            resolve_worker_exe_from(Some(&memfd), Some(Path::new("agentic-org-office"))),
            None,
            "relative argv[0] must fail closed"
        );

        let non_exec = dir.path().join("non-exec-worker");
        std::fs::write(&non_exec, "plain text").expect("write non-exec");
        set_mode(&non_exec, 0o600);
        assert_eq!(
            resolve_worker_exe_from(Some(&memfd), Some(&non_exec)),
            None,
            "non-executable argv[0] must fail closed"
        );
    }
}
