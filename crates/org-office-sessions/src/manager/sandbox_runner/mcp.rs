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
    let worker = std::env::current_exe().map_err(|_| unavailable())?;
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
