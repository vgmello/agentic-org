//! Admit owner-configured stdio tools using the office's active task worktree record.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use org_agent_runtime::{
    McpServer, McpServerName, Rule, RuleScope, RuleTool, SessionSpec, SpecPath,
};
use org_office::git::OfficeGitState;
use org_office::organization_family::records::PermissionPreset;
use org_office::Office;
use org_proto::hiring::{ExecutionTool, StdioToolKind};
use org_proto::{ApiError, ErrorCode};

use crate::preset::PresetConfig;

type WorkingDirs = BTreeMap<McpServerName, PathBuf>;

const DEFAULT_CODEGRAPH_NAME: &str = "codegraph";
const DEFAULT_CODEGRAPH_CANDIDATES: &[&str] =
    &["/usr/local/bin/codegraph", "/opt/homebrew/bin/codegraph"];

pub(super) fn eligible(runtime: &str, preset: PermissionPreset, sandbox_enabled: bool) -> bool {
    matches!(
        runtime,
        "codex" | "claude" | "agy" | "gemini" | "kimi" | "pi"
    ) && sandbox_enabled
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
    admit_servers_with_codegraph_candidates(
        office,
        employee_id,
        spec,
        worktree,
        home,
        tmpdir,
        DEFAULT_CODEGRAPH_CANDIDATES,
    )
}

pub(super) fn admit_servers_with_codegraph_candidates(
    office: &Office,
    employee_id: &str,
    spec: &mut SessionSpec,
    worktree: Option<&Path>,
    home: &Path,
    tmpdir: &Path,
    codegraph_candidates: &[&str],
) -> Result<WorkingDirs, ApiError> {
    let tools_config = office
        .load_agent_execution(employee_id)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not load agent tools"))?
        .map(|cfg| cfg.tools_config)
        .unwrap_or_default();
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
    for tool in &tools_config {
        let Some((name, server, cwd)) = resolve(tool, worktree, &forbidden)? else {
            continue;
        };
        if dirs.insert(name.clone(), cwd).is_some() {
            return Err(invalid("duplicate MCP server name"));
        }
        spec.mcp_servers.insert(name, server);
    }
    let codegraph_name =
        McpServerName::try_from(DEFAULT_CODEGRAPH_NAME).expect("static codegraph name is valid");
    if worktree.is_some() && !dirs.contains_key(&codegraph_name) {
        if let Some(tool) = default_codegraph_tool(codegraph_candidates, &forbidden) {
            if let Some((name, server, cwd)) = resolve(&tool, worktree, &forbidden)? {
                dirs.insert(name.clone(), cwd);
                spec.mcp_servers.insert(name, server);
            }
        }
    }
    Ok(dirs)
}

/// Grants wildcard MCP-server allow rules for every confined MCP server admitted onto `spec`, so
/// Claude Code and ACP (`agy`, `gemini`, `kimi`, `pi`) auto-approve confined tool calls without
/// blocking on human approval (matching Codex's `default_tools_approval_mode="approve"`).
pub(super) fn allow_admitted_servers(spec: &mut SessionSpec, preset_cfg: &mut PresetConfig) {
    let wildcard = RuleTool::try_from("*").expect("static wildcard rule tool is valid");
    for name in spec.mcp_servers.keys() {
        let rule = Rule {
            tool: wildcard.clone(),
            scope: RuleScope::McpServer(name.clone()),
        };
        if !spec.policy.allow.contains(&rule) {
            spec.policy.allow.push(rule.clone());
        }
        if !preset_cfg.policy.allow.contains(&rule) {
            preset_cfg.policy.allow.push(rule);
        }
    }
}

fn default_codegraph_tool(candidates: &[&str], forbidden: &[&Path]) -> Option<ExecutionTool> {
    for raw in candidates {
        let Ok(canonical) = trusted_host_path(Path::new(raw), forbidden) else {
            continue;
        };
        if is_shell(&canonical) || !org_platform::fs::is_safe_executable_file(&canonical) {
            continue;
        }
        let Some(command) = canonical.to_str() else {
            continue;
        };
        return Some(ExecutionTool {
            kind: StdioToolKind::StdioMcp,
            name: DEFAULT_CODEGRAPH_NAME.to_owned(),
            command: command.to_owned(),
            args: vec![
                "serve".to_owned(),
                "--mcp".to_owned(),
                "--no-telemetry".to_owned(),
                "--path".to_owned(),
                "{{worktree}}".to_owned(),
            ],
            worktree_subdir: None,
        });
    }
    None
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
#[path = "mcp_tools_tests.rs"]
mod tests;
