//! Admit owner-configured stdio tools using the office's active task worktree record.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use org_agent_runtime::{McpServer, McpServerName, SessionSpec, SpecPath};
use org_office::git::OfficeGitState;
use org_office::organization_family::records::PermissionPreset;
use org_office::Office;
use org_proto::hiring::ExecutionTool;
use org_proto::{ApiError, ErrorCode};

type WorkingDirs = BTreeMap<McpServerName, PathBuf>;

pub(super) fn eligible(runtime: &str, preset: PermissionPreset, sandbox_enabled: bool) -> bool {
    matches!(runtime, "codex" | "claude")
        && sandbox_enabled
        && matches!(
            preset,
            PermissionPreset::WorkspaceEdits | PermissionPreset::AutonomousSandboxed
        )
}

pub(super) fn active_task_worktree(
    office: &Office,
    employee_id: &str,
    task_ref: Option<&str>,
) -> Result<Option<PathBuf>, ApiError> {
    let office_id = &office.info().office_id;
    let state = OfficeGitState::load(office.runtime_root(), office_id)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not read task worktrees"))?;
    Ok(select_active_worktree(
        &state,
        office_id,
        employee_id,
        task_ref,
    ))
}

fn select_active_worktree(
    state: &OfficeGitState,
    office_id: &str,
    employee_id: &str,
    task_ref: Option<&str>,
) -> Option<PathBuf> {
    let mut matches = state.workspaces.values().filter(|ws| {
        ws.office_id == office_id
            && ws.employee_id == employee_id
            && ws.state == "active"
            && match task_ref {
                Some(task_ref) => ws.task_key == task_ref || ws.task_id == task_ref,
                None => true,
            }
    });
    let ws = matches.next()?;
    // A task with several repositories—or an employee with multiple active task worktrees
    // woken without an explicit task_ref—must not implicitly guess between worktrees.
    if matches.next().is_some() {
        return None;
    }
    let root = Path::new(&ws.worktree_path);
    if root.is_absolute() && root.is_dir() && root.canonicalize().is_ok_and(|p| p == root) {
        Some(root.to_owned())
    } else {
        None
    }
}

pub(super) fn admit_servers(
    office: &Office,
    employee_id: &str,
    spec: &mut SessionSpec,
    worktree: Option<&Path>,
    home: &Path,
    tmpdir: &Path,
) -> Result<WorkingDirs, ApiError> {
    let Some(config) = office
        .load_agent_execution(employee_id)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not load agent tools"))?
    else {
        return Ok(BTreeMap::new());
    };
    let mut forbidden: Vec<&Path> = spec
        .sandbox
        .writable_roots
        .iter()
        .map(|path| Path::new(path.as_str()))
        .collect();
    forbidden.extend([
        home,
        tmpdir,
        office.runtime_root(),
        office.durable_root(),
        Path::new("/tmp"),
    ]);
    let mut dirs = BTreeMap::new();
    for tool in &config.tools_config {
        let Some((name, server, cwd)) = resolve(tool, worktree, &forbidden)? else {
            continue;
        };
        if dirs.insert(name.clone(), cwd).is_some() {
            return Err(invalid("duplicate MCP server name"));
        }
        spec.mcp_servers.insert(name, server);
    }
    Ok(dirs)
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

fn resolve(
    tool: &ExecutionTool,
    worktree: Option<&Path>,
    forbidden: &[&Path],
) -> Result<Option<(McpServerName, McpServer, PathBuf)>, ApiError> {
    let name = McpServerName::try_from(tool.name.as_str())
        .ok()
        .filter(|_| tool.name.len() <= 32 && !tool.name.bytes().any(|b| b.is_ascii_uppercase()))
        .ok_or_else(|| invalid("invalid MCP server name"))?;
    let needs_root = tool.worktree_subdir.is_some()
        || tool
            .args
            .iter()
            .any(|arg| matches!(arg.as_str(), "{{worktree}}" | "{{worktree_subdir}}"));
    if needs_root && worktree.is_none() {
        return Ok(None);
    }
    let root = worktree.unwrap_or(Path::new("/"));
    let cwd = match &tool.worktree_subdir {
        None => root.to_owned(),
        Some(subdir) => {
            let path = Path::new(subdir);
            if path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(invalid("invalid MCP worktree subdirectory"));
            }
            let cwd = root.join(path);
            if !cwd.is_dir() || !cwd.canonicalize().is_ok_and(|p| p == cwd) {
                return Err(invalid(
                    "MCP worktree subdirectory must be a real directory without symlinks",
                ));
            }
            cwd
        }
    };
    let path = Path::new(&tool.command);
    let canonical = trusted_host_path(path, forbidden)?;
    if path != canonical
        || is_shell(&canonical)
        || !org_platform::fs::is_safe_executable_file(&canonical)
    {
        return Err(invalid(
            "MCP command must be a canonical host executable other than a shell",
        ));
    }
    let command = SpecPath::try_from(tool.command.as_str())
        .map_err(|_| invalid("invalid MCP executable path"))?;
    let args = tool
        .args
        .iter()
        .map(|arg| resolve_argument(arg, root, &cwd, forbidden))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some((name, McpServer { command, args }, cwd)))
}

fn resolve_argument(
    arg: &str,
    root: &Path,
    cwd: &Path,
    forbidden: &[&Path],
) -> Result<String, ApiError> {
    let path = match arg {
        "{{worktree}}" => root,
        "{{worktree_subdir}}" => cwd,
        _ => {
            let value = arg
                .split_once('=')
                .filter(|_| arg.starts_with('-'))
                .map_or(arg, |(_, value)| value);
            if value.contains("{{") || value.contains("}}") || arg.chars().any(char::is_control) {
                return Err(invalid("invalid MCP argument"));
            }
            if value.starts_with('/') {
                let canonical = trusted_host_path(Path::new(value), forbidden)?;
                if is_shell(&canonical) {
                    return Err(invalid("MCP arguments cannot select a shell"));
                }
                let target = canonical
                    .to_str()
                    .ok_or_else(|| invalid("invalid MCP host path"))?;
                let prefix = &arg[..arg.len() - value.len()];
                return Ok(format!("{prefix}{target}"));
            } else if value.contains('/')
                || value.starts_with('.')
                || (!value.is_empty() && cwd.join(value).exists())
            {
                return Err(invalid(
                    "MCP path arguments require a trusted absolute path or a worktree placeholder",
                ));
            }
            return Ok(arg.to_owned());
        }
    };
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("invalid MCP workspace path"))
}

fn trusted_host_path(path: &Path, forbidden: &[&Path]) -> Result<PathBuf, ApiError> {
    let err = || invalid("MCP host paths must exist outside agent-writable directories");
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(err());
    }
    let canonical = path.canonicalize().map_err(|_| err())?;
    let visible = |p: &Path| {
        org_platform::confinement::mcp_tool_roots()
            .iter()
            .any(|root| p.starts_with(root))
    };
    if !visible(path) || !visible(&canonical) {
        return Err(invalid(
            "MCP host path is outside the platform tool directories",
        ));
    }
    if forbidden
        .iter()
        .any(|dir| path.starts_with(dir) || canonical.starts_with(dir))
    {
        return Err(err());
    }
    Ok(canonical)
}

fn is_shell(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some("sh" | "bash" | "dash" | "zsh" | "env" | "fish" | "ksh" | "csh" | "tcsh")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_proto::hiring::StdioToolKind;

    #[test]
    fn only_edit_capable_sandboxed_sessions_admit_tools() {
        for preset in [
            PermissionPreset::ReadOnly,
            PermissionPreset::SafeAsk,
            PermissionPreset::OperatorSandboxed,
        ] {
            assert!(!eligible("codex", preset, true));
        }
        assert!(!eligible("codex", PermissionPreset::WorkspaceEdits, false));
        assert!(eligible("codex", PermissionPreset::WorkspaceEdits, true));
    }

    #[test]
    fn expands_only_canonical_worktree_paths_and_rejects_untrusted_commands() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("ui")).unwrap();
        let host = Path::new("/usr/bin/true").canonicalize().unwrap();
        let tool = ExecutionTool {
            kind: StdioToolKind::StdioMcp,
            name: "language".into(),
            command: host.to_str().unwrap().into(),
            args: vec!["--workspace".into(), "{{worktree_subdir}}".into()],
            worktree_subdir: Some("ui".into()),
        };
        let resolve_tool = |config: &ExecutionTool| resolve(config, Some(&root), &[&root]);
        let (_, server, cwd) = resolve_tool(&tool).unwrap().unwrap();
        assert_eq!(cwd, root.join("ui"));
        assert_eq!(server.args[1], cwd.to_str().unwrap());
        assert!(resolve(&tool, None, &[&root]).unwrap().is_none());

        std::fs::copy(host, root.join("binary")).unwrap();
        let outside = root.join("binary");
        let outside_command = ExecutionTool {
            command: outside.to_str().unwrap().into(),
            ..tool.clone()
        };
        assert!(resolve(&outside_command, Some(&root), &[]).is_err());
        assert!(resolve_argument(outside.to_str().unwrap(), &root, &root, &[]).is_err());
        let shell = Path::new("/bin/sh").canonicalize().unwrap();
        for path in [Path::new("relative"), &shell, &root.join("binary")] {
            let config = ExecutionTool {
                command: path.to_str().unwrap().into(),
                ..tool.clone()
            };
            assert!(resolve_tool(&config).is_err());
        }
        let config = ExecutionTool {
            args: vec![root.join("binary").to_str().unwrap().into()],
            ..tool.clone()
        };
        assert!(resolve_tool(&config).is_err());
        org_platform::fs::create_symlink(Path::new("/"), &root.join("link")).unwrap();
        for dir in ["link", "../outside", "/absolute"] {
            let config = ExecutionTool {
                worktree_subdir: Some(dir.into()),
                ..tool.clone()
            };
            assert!(resolve_tool(&config).is_err());
        }
    }

    #[test]
    fn select_active_worktree_falls_back_only_to_single_unambiguous_active_tree() {
        use org_office::git::TaskWorkspaceRecord;

        let temp = tempfile::tempdir().unwrap();
        let root_a = temp.path().canonicalize().unwrap().join("wt-a");
        let root_b = temp.path().canonicalize().unwrap().join("wt-b");
        std::fs::create_dir(&root_a).unwrap();
        std::fs::create_dir(&root_b).unwrap();

        let mk =
            |task_key: &str, repo: &str, emp: &str, path: &Path, st: &str| TaskWorkspaceRecord {
                office_id: "off-1".into(),
                employee_id: emp.into(),
                task_id: format!("id-{task_key}"),
                task_key: task_key.into(),
                repository_id: repo.into(),
                repository_key: None,
                branch: format!("task/{task_key}"),
                worktree_path: path.to_str().unwrap().into(),
                admin_dir_name: String::new(),
                base_commit: "0000".into(),
                pushed_head: None,
                state: st.into(),
            };

        let mut state = OfficeGitState::default();
        assert_eq!(select_active_worktree(&state, "off-1", "emp-1", None), None);

        // One active worktree + one cleaned + another employee's active tree -> unambiguous.
        state
            .workspaces
            .insert("a".into(), mk("T-A1", "r1", "emp-1", &root_a, "active"));
        state.workspaces.insert(
            "cleaned".into(),
            mk("T-A0", "r1", "emp-1", &root_b, "cleaned"),
        );
        state
            .workspaces
            .insert("other".into(), mk("T-A9", "r1", "emp-2", &root_b, "active"));
        assert_eq!(
            select_active_worktree(&state, "off-1", "emp-1", None),
            Some(root_a.clone())
        );
        assert_eq!(
            select_active_worktree(&state, "off-1", "emp-1", Some("T-A1")),
            Some(root_a.clone())
        );
        assert_eq!(
            select_active_worktree(&state, "off-1", "emp-1", Some("T-A2")),
            None
        );

        // Second active worktree for emp-1 -> None without task_ref, exact match with task_ref.
        state
            .workspaces
            .insert("b".into(), mk("T-A2", "r1", "emp-1", &root_b, "active"));
        assert_eq!(select_active_worktree(&state, "off-1", "emp-1", None), None);
        assert_eq!(
            select_active_worktree(&state, "off-1", "emp-1", Some("T-A2")),
            Some(root_b)
        );
    }
}
