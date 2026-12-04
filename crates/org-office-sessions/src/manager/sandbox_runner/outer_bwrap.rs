//! Office-owned outer Linux `bwrap` launch-plan builder for runtimes that declare
//! `RuntimeHostProfile::uses_outer_bwrap_sandbox` (`T-A681` / `doc-35`).
//!
//! Translates the pruned [`SessionSpec`] sandbox grants/denies and [`LaunchContext`] paths into a
//! [`org_platform::confinement::RuntimeBwrapConfig`] while stripping the superseded vendor
//! sandbox CLI flag (e.g. `--sandbox`) from [`LaunchPlan::args`].

use std::path::{Component, Path, PathBuf};

use org_agent_runtime::{LaunchContext, LaunchPlan, PathPattern, RuntimeHostProfile, SessionSpec};
use org_platform::confinement::OuterSandboxConfig;
use org_proto::{ApiError, ErrorCode};

/// Builds the outer `bwrap` confinement plan for `launch` and strips any superseded vendor
/// sandbox flag from `launch.args`.
pub(super) fn plan(
    host_profile: RuntimeHostProfile,
    spec: &SessionSpec,
    ctx: &LaunchContext,
    allow_host_auth: bool,
    launch: &mut LaunchPlan,
) -> Result<OuterSandboxConfig, ApiError> {
    if !spec.sandbox.enabled {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "outer bwrap confinement requested for an unsandboxed session",
        ));
    }
    if let Some(flag) = host_profile.outer_sandbox_superseded_flag {
        launch.args.retain(|arg| arg != flag);
    }

    let mut writable_roots: Vec<PathBuf> = spec
        .sandbox
        .writable_roots
        .iter()
        .map(|p| PathBuf::from(p.as_str()))
        .collect();
    push_unique_path(&mut writable_roots, PathBuf::from(ctx.tmpdir.as_str()));
    push_unique_path(&mut writable_roots, PathBuf::from(ctx.runtime_dir.as_str()));
    if allow_host_auth {
        if let Some(cfg_dir) = &ctx.config_dir {
            push_unique_path(&mut writable_roots, PathBuf::from(cfg_dir.as_str()));
        }
    }

    let required_config_paths = collect_required_config_paths(host_profile, ctx, allow_host_auth);

    let mut deny_write = Vec::new();
    for pat in &spec.sandbox.deny_write {
        if let Some(candidate) = pattern_base_path(pat) {
            push_unique_path(&mut deny_write, candidate);
        }
    }

    let mut deny_read = Vec::new();
    for pat in &spec.sandbox.deny_read {
        if let Some(candidate) = pattern_base_path(pat) {
            if !is_required_config_path(&candidate, &required_config_paths) {
                push_unique_path(&mut deny_read, candidate);
            }
        }
    }

    Ok(OuterSandboxConfig {
        writable_roots,
        deny_write,
        deny_read,
        cwd: PathBuf::from(launch.cwd.as_str()),
    })
}

fn push_unique_path(out: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !out.contains(&candidate) {
        out.push(candidate);
    }
}

fn is_plain_relative(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.is_empty() && !p.is_absolute() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

fn normalize_parent_keep_leaf(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map(|cp| cp.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

fn collect_required_config_paths(
    host_profile: RuntimeHostProfile,
    ctx: &LaunchContext,
    allow_host_auth: bool,
) -> Vec<PathBuf> {
    if !allow_host_auth {
        return Vec::new();
    }
    let Some(cfg_dir) = &ctx.config_dir else {
        return Vec::new();
    };
    let base = Path::new(cfg_dir.as_str());
    let mut out = Vec::new();
    for &rel in host_profile.outer_sandbox_required_config_files {
        if !is_plain_relative(rel) {
            continue;
        }
        let joined = base.join(rel);
        let normalized = normalize_parent_keep_leaf(&joined);
        push_unique_path(&mut out, joined);
        push_unique_path(&mut out, normalized);
    }
    out
}

fn is_required_config_path(candidate: &Path, required: &[PathBuf]) -> bool {
    if required.is_empty() {
        return false;
    }
    if required.iter().any(|req| req == candidate) {
        return true;
    }
    let norm = normalize_parent_keep_leaf(candidate);
    required.iter().any(|req| req == &norm)
}

fn strip_dir_glob(raw: &str) -> &str {
    let mut s = raw;
    while let Some(shorter) = s.strip_suffix("/**") {
        s = shorter;
    }
    if s.len() == raw.len() {
        return raw.strip_suffix("/*").unwrap_or(raw);
    }
    s
}

/// Converts a sandbox [`PathPattern`] into a concrete host path for `bwrap`:
/// concrete paths and trailing whole-segment `/*` or `/**` globs reduce to their base path
/// (note `PathPattern` already enforces that `*` and `**` only appear as whole segments).
fn pattern_base_path(pat: &PathPattern) -> Option<PathBuf> {
    let stripped = strip_dir_glob(pat.as_str());
    if stripped.is_empty() || stripped == "/" || stripped.contains(['*', '?', '[']) {
        return None;
    }
    Some(PathBuf::from(stripped))
}

#[cfg(test)]
mod tests {
    use org_agent_runtime::{
        AgentIdentity, AgentName, PermissionMode, PermissionPolicy, RuntimeId, SandboxSpec,
        SessionKind, SpecPath, Stdio, StopPlan,
    };

    use super::*;

    fn sample_profile() -> RuntimeHostProfile {
        RuntimeHostProfile {
            host_config_subdir: Some(".gemini"),
            config_credential_files: &[
                "antigravity-cli/antigravity-oauth-token",
                "oauth_creds.json",
                "settings.json",
            ],
            uses_mount_mask_sandbox: true,
            uses_outer_os_sandbox: true,
            outer_sandbox_superseded_flag: Some("--sandbox"),
            outer_sandbox_required_config_files: &["antigravity-cli/antigravity-oauth-token"],
            ..RuntimeHostProfile::default()
        }
    }

    fn sample_spec_and_launch(
        root: &Path,
        writable_roots: Vec<SpecPath>,
        deny_write: Vec<PathPattern>,
        deny_read: Vec<PathPattern>,
    ) -> (SessionSpec, LaunchPlan) {
        let ws = SpecPath::try_from(root.join("ws").to_str().unwrap()).unwrap();
        let spec = SessionSpec {
            runtime: RuntimeId::try_from("agy").unwrap(),
            kind: SessionKind::Home {},
            agent: AgentIdentity {
                name: AgentName::try_from("probe").unwrap(),
                description: "Probe".into(),
                prompt: "You are probe.".into(),
            },
            model: None,
            effort: None,
            workspace: ws.clone(),
            read_only_dirs: Vec::new(),
            instructions: String::new(),
            repository_instructions: String::new(),
            permission_mode: PermissionMode::Ask,
            policy: PermissionPolicy {
                version: 1,
                allow: Vec::new(),
                deny: Vec::new(),
            },
            sandbox: SandboxSpec {
                enabled: true,
                writable_roots,
                deny_write,
                deny_read,
                allowed_unix_sockets: Vec::new(),
            },
            mcp_servers: Default::default(),
            tools: None,
            operator_shell_prefixes: Vec::new(),
        };
        let launch = LaunchPlan {
            program: PathBuf::from("/usr/local/bin/agy"),
            args: vec![
                "acp".into(),
                "--stdio".into(),
                "--sandbox".into(),
                "--disable-telemetry".into(),
            ],
            cwd: ws,
            env_add: Vec::new(),
            dirs: Vec::new(),
            files: Vec::new(),
            stdio: Stdio::Piped,
            runtime_session_id: None,
            stop: StopPlan { steps: Vec::new() },
            cleanup_after_exit: Vec::new(),
            secret_env_names: Vec::new(),
            auth_env_names: Vec::new(),
        };
        (spec, launch)
    }

    #[test]
    fn host_auth_plan_strips_sandbox_flag_and_exempts_only_required_oauth_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let rt = root.join("runtime");
        let tmpdir = root.join("tmp");
        let gemini = root.join(".gemini");
        let oauth = gemini.join("antigravity-cli/antigravity-oauth-token");
        let other_cred = gemini.join("oauth_creds.json");
        let cargo_dir = root.join(".cargo");
        let cargo_creds = cargo_dir.join("credentials.toml");
        let protected = root.join("protected");
        let objects_info = root.join("repo.git/objects/info");
        for d in [
            &ws,
            &rt,
            &tmpdir,
            oauth.parent().unwrap(),
            &cargo_dir,
            &protected,
            &objects_info,
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&oauth, b"tok").unwrap();
        std::fs::write(&other_cred, b"other").unwrap();
        std::fs::write(&cargo_creds, b"cargo").unwrap();

        let ctx = LaunchContext {
            runtime_path: PathBuf::from("/usr/local/bin/agy"),
            runtime_version: None,
            runtime_dir: SpecPath::try_from(rt.to_str().unwrap()).unwrap(),
            tmpdir: SpecPath::try_from(tmpdir.to_str().unwrap()).unwrap(),
            office_env_names: Vec::new(),
            new_session_id: None,
            resume: None,
            config_dir: Some(SpecPath::try_from(gemini.to_str().unwrap()).unwrap()),
        };

        let (spec, mut launch) = sample_spec_and_launch(
            &root,
            vec![SpecPath::try_from(ws.to_str().unwrap()).unwrap()],
            vec![PathPattern::try_from(objects_info.to_str().unwrap()).unwrap()],
            vec![
                PathPattern::try_from(oauth.to_str().unwrap()).unwrap(),
                PathPattern::try_from(other_cred.to_str().unwrap()).unwrap(),
                PathPattern::try_from(cargo_creds.to_str().unwrap()).unwrap(),
                PathPattern::try_from(format!("{}/**", protected.display()).as_str()).unwrap(),
            ],
        );

        let cfg = plan(sample_profile(), &spec, &ctx, true, &mut launch).unwrap();
        assert!(!launch.args.iter().any(|a| a == "--sandbox"));
        assert!(launch.args.iter().any(|a| a == "acp"));
        assert!(cfg.writable_roots.contains(&ws));
        assert!(cfg.writable_roots.contains(&rt));
        assert!(cfg.writable_roots.contains(&tmpdir));
        assert!(cfg.writable_roots.contains(&gemini));
        assert!(cfg.deny_write.contains(&objects_info));
        assert!(!cfg.deny_read.contains(&oauth));
        assert!(cfg.deny_read.contains(&other_cred));
        assert!(cfg.deny_read.contains(&cargo_creds));
        assert!(cfg.deny_read.contains(&protected));
    }

    #[test]
    fn read_only_and_vault_only_plans_keep_workspace_and_host_config_unmounted_writable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let rt = root.join("runtime");
        let tmpdir = root.join("tmp");
        let gemini = root.join(".gemini");
        for d in [&ws, &rt, &tmpdir, &gemini] {
            std::fs::create_dir_all(d).unwrap();
        }
        let ctx = LaunchContext {
            runtime_path: PathBuf::from("/usr/local/bin/agy"),
            runtime_version: None,
            runtime_dir: SpecPath::try_from(rt.to_str().unwrap()).unwrap(),
            tmpdir: SpecPath::try_from(tmpdir.to_str().unwrap()).unwrap(),
            office_env_names: Vec::new(),
            new_session_id: None,
            resume: None,
            config_dir: None,
        };
        // Read-only preset leaves `spec.sandbox.writable_roots` empty; `.gemini` stays denied.
        let (spec, mut launch) = sample_spec_and_launch(
            &root,
            Vec::new(),
            Vec::new(),
            vec![PathPattern::try_from(format!("{}/**", gemini.display()).as_str()).unwrap()],
        );
        let cfg = plan(sample_profile(), &spec, &ctx, false, &mut launch).unwrap();
        assert!(!cfg.writable_roots.contains(&ws));
        assert!(!cfg.writable_roots.contains(&gemini));
        assert!(cfg.writable_roots.contains(&rt));
        assert!(cfg.writable_roots.contains(&tmpdir));
        assert!(cfg.deny_read.contains(&gemini));
    }
}
