//! Office-owned outer Linux `bwrap` launch-plan builder for runtimes that declare
//! `RuntimeHostProfile::uses_outer_os_sandbox` (`T-A681` / `doc-35`).
//!
//! Translates the pruned [`SessionSpec`] sandbox grants/denies and [`LaunchContext`] paths into an
//! [`org_platform::confinement::OuterSandboxConfig`] while stripping the superseded vendor
//! sandbox CLI flag (e.g. `--sandbox`) from [`LaunchPlan::args`].
//!
//! Security invariants:
//! - `ctx.runtime_dir` is NEVER mounted writable (protects `session-binding-*.v1`, `agents/`, and
//!   `attachments/` per `LaunchContext::runtime_dir` contract).
//! - Host `ctx.config_dir` (e.g. `$HOME/.gemini`) is NEVER mounted writable; instead, it is
//!   shadowed by a fresh writable `--tmpfs` (`ephemeral_overlays`), with ONLY the declared host
//!   subscription token file mounted read-only (`overlay_readonly_files`) when `allow_host_auth`.
//! - Under writable presets (`!spec.sandbox.writable_roots.is_empty()`), per-agent persistence
//!   subdirs (`brain`, `conversations`) are created descriptor-pinned (`OwnerOnlyDir`, `O_NOFOLLOW`)
//!   inside `<agent_home>/<host_config_subdir>/` and bind-mounted into the ephemeral overlay so
//!   per-agent resume and transcript export work without ever touching host `$HOME/.gemini`.
//! - Under read-only presets (`ReadOnly`, `OperatorSandboxed`), ZERO workspace or persistent
//!   subdirs are mounted writable.

use std::path::{Component, Path, PathBuf};

use org_agent_runtime::{LaunchContext, LaunchPlan, PathPattern, RuntimeHostProfile, SessionSpec};
use org_platform::confinement::OuterSandboxConfig;
use org_platform::fs::OwnerOnlyDir;
use org_proto::{ApiError, ErrorCode};

/// Builds the outer OS confinement plan for `launch` and strips any superseded vendor
/// sandbox flag from `launch.args`.
pub(super) fn plan(
    host_profile: RuntimeHostProfile,
    spec: &SessionSpec,
    ctx: &LaunchContext,
    agent_home: &Path,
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

    // Never mount `ctx.runtime_dir` or host `ctx.config_dir` writable; `spec.sandbox.writable_roots`
    // is empty on read-only presets (`ReadOnly`, `OperatorSandboxed`).
    let preset_is_writable = !spec.sandbox.writable_roots.is_empty();
    let mut writable_roots: Vec<PathBuf> = spec
        .sandbox
        .writable_roots
        .iter()
        .map(|p| PathBuf::from(p.as_str()))
        .collect();
    push_unique_path(&mut writable_roots, PathBuf::from(ctx.tmpdir.as_str()));

    let mut ephemeral_overlays = Vec::new();
    let mut overlay_writable_binds = Vec::new();
    let mut overlay_readonly_files = Vec::new();

    let state_dir = resolve_runtime_state_dir(host_profile, ctx, allow_host_auth)?;
    if let Some(state_dir) = state_dir {
        push_unique_path(&mut ephemeral_overlays, state_dir.clone());
        if preset_is_writable {
            if let Some(host_subdir) = host_profile
                .host_config_subdir
                .filter(|s| is_plain_relative(s))
            {
                let agent_state_base =
                    ensure_owner_only_subdir(agent_home, Path::new(host_subdir))?;
                for &sub in host_profile.outer_sandbox_persist_subdirs {
                    if !is_plain_relative(sub) {
                        continue;
                    }
                    let src = ensure_owner_only_subdir(&agent_state_base, Path::new(sub))?;
                    let dst = state_dir.join(sub);
                    overlay_writable_binds.push((src, dst));
                }
            }
        }
        if let Some(cfg_dir) = &ctx.config_dir {
            let base = Path::new(cfg_dir.as_str());
            if allow_host_auth || base == state_dir.as_path() {
                for &rel in host_profile.outer_sandbox_required_config_files {
                    if !is_plain_relative(rel) {
                        continue;
                    }
                    let tok_path = base.join(rel);
                    if std::fs::symlink_metadata(&tok_path)
                        .is_ok_and(|meta| meta.file_type().is_file())
                    {
                        let dst = state_dir.join(rel);
                        overlay_readonly_files.push((tok_path, dst));
                    }
                }
            }
        }
    }

    let mut deny_write = Vec::new();
    for pat in &spec.sandbox.deny_write {
        if let Some(candidate) = pattern_base_path(pat) {
            push_unique_path(&mut deny_write, candidate);
        }
    }

    let mut deny_read = Vec::new();
    for pat in &spec.sandbox.deny_read {
        if let Some(candidate) = pattern_base_path(pat) {
            push_unique_path(&mut deny_read, candidate);
        }
    }

    Ok(OuterSandboxConfig {
        writable_roots,
        deny_write,
        deny_read,
        ephemeral_overlays,
        overlay_writable_binds,
        overlay_readonly_files,
        cwd: PathBuf::from(launch.cwd.as_str()),
    })
}

fn resolve_runtime_state_dir(
    host_profile: RuntimeHostProfile,
    ctx: &LaunchContext,
    allow_host_auth: bool,
) -> Result<Option<PathBuf>, ApiError> {
    if allow_host_auth {
        if let Some(cfg_dir) = &ctx.config_dir {
            return Ok(Some(PathBuf::from(cfg_dir.as_str())));
        }
    }
    if let Some(rel) = host_profile
        .outer_sandbox_isolated_state_rel
        .filter(|s| is_plain_relative(s))
    {
        let created =
            ensure_owner_only_subdir(Path::new(ctx.runtime_dir.as_str()), Path::new(rel))?;
        return Ok(Some(created));
    }
    Ok(None)
}

/// Walks and creates every plain relative segment beneath `base` using descriptor-pinned
/// `OwnerOnlyDir` (`O_DIRECTORY | O_NOFOLLOW`), failing closed if any segment is a symlink or
/// non-owner directory.
fn ensure_owner_only_subdir(base: &Path, rel: &Path) -> Result<PathBuf, ApiError> {
    let uid = org_platform::fs::effective_uid().map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not determine current account uid for sandbox state directory",
        )
    })?;
    let canon_base = base.canonicalize().map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not resolve sandbox state base directory",
        )
    })?;
    let mut dir = OwnerOnlyDir::open(&canon_base, uid).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "sandbox state base directory failed owner-only verification",
        )
    })?;
    let mut full = canon_base;
    for comp in rel.components() {
        let Component::Normal(seg) = comp else {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid relative sandbox state path",
            ));
        };
        dir = dir.open_or_create_child(seg, uid).map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not prepare owner-only sandbox state directory (symlink or permissions error)",
            )
        })?;
        full.push(seg);
    }
    Ok(full)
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
    use std::os::unix::fs::PermissionsExt as _;

    use org_agent_runtime::{
        AgentIdentity, AgentName, PermissionMode, PermissionPolicy, RuntimeId, SandboxSpec,
        SessionKind, SpecPath, Stdio, StopPlan,
    };

    use super::*;

    fn make_private_dir(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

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
            outer_sandbox_isolated_state_rel: Some("gemini"),
            outer_sandbox_persist_subdirs: &[
                "antigravity-cli/brain",
                "antigravity-cli/conversations",
            ],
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
    fn host_auth_writable_plan_overlays_config_dir_keeps_runtime_dir_ro_and_persists_agent_state() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let agent_home = root.join("agent_home");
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
            &agent_home,
            &rt,
            &tmpdir,
            oauth.parent().unwrap(),
            &cargo_dir,
            &protected,
            &objects_info,
        ] {
            make_private_dir(d);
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

        let cfg = plan(
            sample_profile(),
            &spec,
            &ctx,
            &agent_home,
            true,
            &mut launch,
        )
        .unwrap();
        assert!(!launch.args.iter().any(|a| a == "--sandbox"));
        assert!(launch.args.iter().any(|a| a == "acp"));
        assert!(cfg.writable_roots.contains(&ws));
        assert!(cfg.writable_roots.contains(&tmpdir));
        // Neither `runtime_dir` nor host `$HOME/.gemini` is ever mounted writable.
        assert!(!cfg.writable_roots.contains(&rt));
        assert!(!cfg.writable_roots.contains(&gemini));
        // Host `$HOME/.gemini` is shadowed by a fresh `--tmpfs`, with read-only OAuth token and
        // per-agent `brain`/`conversations` backed by `<agent_home>/.gemini/`.
        assert_eq!(cfg.ephemeral_overlays, vec![gemini.clone()]);
        assert_eq!(cfg.overlay_readonly_files, vec![(oauth.clone(), oauth)]);
        assert_eq!(
            cfg.overlay_writable_binds,
            vec![
                (
                    agent_home.join(".gemini/antigravity-cli/brain"),
                    gemini.join("antigravity-cli/brain"),
                ),
                (
                    agent_home.join(".gemini/antigravity-cli/conversations"),
                    gemini.join("antigravity-cli/conversations"),
                ),
            ]
        );
        assert!(cfg.deny_write.contains(&objects_info));
        assert!(cfg.deny_read.contains(&cargo_creds));
        assert!(cfg.deny_read.contains(&protected));
    }

    #[test]
    fn read_only_and_vault_only_plans_never_write_host_config_or_runtime_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let agent_home = root.join("agent_home");
        let rt = root.join("runtime");
        let tmpdir = root.join("tmp");
        let gemini = root.join(".gemini");
        let oauth = gemini.join("antigravity-cli/antigravity-oauth-token");
        for d in [&ws, &agent_home, &rt, &tmpdir, oauth.parent().unwrap()] {
            make_private_dir(d);
        }
        std::fs::write(&oauth, b"tok").unwrap();

        // 1. ReadOnly / OperatorSandboxed with host auth: zero workspace or persistent binds,
        //    only ephemeral tmpfs over `$HOME/.gemini` + read-only OAuth token.
        let ro_ctx = LaunchContext {
            runtime_path: PathBuf::from("/usr/local/bin/agy"),
            runtime_version: None,
            runtime_dir: SpecPath::try_from(rt.to_str().unwrap()).unwrap(),
            tmpdir: SpecPath::try_from(tmpdir.to_str().unwrap()).unwrap(),
            office_env_names: Vec::new(),
            new_session_id: None,
            resume: None,
            config_dir: Some(SpecPath::try_from(gemini.to_str().unwrap()).unwrap()),
        };
        let (ro_spec, mut ro_launch) =
            sample_spec_and_launch(&root, Vec::new(), Vec::new(), Vec::new());
        let ro_cfg = plan(
            sample_profile(),
            &ro_spec,
            &ro_ctx,
            &agent_home,
            true,
            &mut ro_launch,
        )
        .unwrap();
        assert_eq!(ro_cfg.writable_roots, vec![tmpdir.clone()]);
        assert_eq!(ro_cfg.ephemeral_overlays, vec![gemini.clone()]);
        assert!(ro_cfg.overlay_writable_binds.is_empty());
        assert_eq!(ro_cfg.overlay_readonly_files, vec![(oauth.clone(), oauth)]);
        assert!(!agent_home.join(".gemini").exists());

        // 2. Vault-only (`!allow_host_auth`): `$HOME/.gemini` stays in `deny_read`, `<rt>/gemini`
        //    gets an ephemeral overlay, and `rt` itself is never writable.
        let vault_ctx = LaunchContext {
            config_dir: None,
            ..ro_ctx
        };
        let (vault_spec, mut vault_launch) = sample_spec_and_launch(
            &root,
            Vec::new(),
            Vec::new(),
            vec![PathPattern::try_from(format!("{}/**", gemini.display()).as_str()).unwrap()],
        );
        let vault_cfg = plan(
            sample_profile(),
            &vault_spec,
            &vault_ctx,
            &agent_home,
            false,
            &mut vault_launch,
        )
        .unwrap();
        assert_eq!(vault_cfg.writable_roots, vec![tmpdir]);
        assert!(!vault_cfg.writable_roots.contains(&rt));
        assert_eq!(vault_cfg.ephemeral_overlays, vec![rt.join("gemini")]);
        assert!(vault_cfg.overlay_writable_binds.is_empty());
        assert!(vault_cfg.overlay_readonly_files.is_empty());
        assert!(vault_cfg.deny_read.contains(&gemini));
    }

    #[test]
    fn writable_plan_refuses_symlinked_agent_home_state_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let agent_home = root.join("agent_home");
        let outside = root.join("outside");
        let rt = root.join("runtime");
        let tmpdir = root.join("tmp");
        let gemini = root.join(".gemini");
        for d in [&ws, &agent_home, &outside, &rt, &tmpdir, &gemini] {
            make_private_dir(d);
        }
        std::os::unix::fs::symlink(&outside, agent_home.join(".gemini")).unwrap();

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
            Vec::new(),
            Vec::new(),
        );
        let err = plan(
            sample_profile(),
            &spec,
            &ctx,
            &agent_home,
            true,
            &mut launch,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageError);
    }

    #[test]
    fn vault_materialized_config_dir_overlays_runtime_state_and_binds_token_readonly_without_host_gemini(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let agent_home = root.join("agent_home");
        let rt = root.join("runtime");
        let tmpdir = root.join("tmp");
        let host_gemini = root.join(".gemini");
        let isolated_gemini = rt.join("gemini");
        let vault_tok = isolated_gemini.join("antigravity-cli/antigravity-oauth-token");
        for d in [
            &ws,
            &agent_home,
            &rt,
            &tmpdir,
            &host_gemini,
            vault_tok.parent().unwrap(),
        ] {
            make_private_dir(d);
        }
        std::fs::write(&vault_tok, b"{\"access_token\":\"ya29.vault\"}").unwrap();

        let ctx = LaunchContext {
            runtime_path: PathBuf::from("/usr/local/bin/agy"),
            runtime_version: None,
            runtime_dir: SpecPath::try_from(rt.to_str().unwrap()).unwrap(),
            tmpdir: SpecPath::try_from(tmpdir.to_str().unwrap()).unwrap(),
            office_env_names: Vec::new(),
            new_session_id: None,
            resume: None,
            config_dir: Some(SpecPath::try_from(isolated_gemini.to_str().unwrap()).unwrap()),
        };
        let (spec, mut launch) = sample_spec_and_launch(
            &root,
            vec![SpecPath::try_from(ws.to_str().unwrap()).unwrap()],
            Vec::new(),
            vec![PathPattern::try_from(format!("{}/**", host_gemini.display()).as_str()).unwrap()],
        );
        let cfg = plan(
            sample_profile(),
            &spec,
            &ctx,
            &agent_home,
            false,
            &mut launch,
        )
        .unwrap();
        assert!(!cfg.writable_roots.contains(&rt));
        assert_eq!(cfg.ephemeral_overlays, vec![isolated_gemini.clone()]);
        assert_eq!(
            cfg.overlay_readonly_files,
            vec![(vault_tok.clone(), vault_tok)]
        );
        assert_eq!(
            cfg.overlay_writable_binds,
            vec![
                (
                    agent_home.join(".gemini/antigravity-cli/brain"),
                    isolated_gemini.join("antigravity-cli/brain"),
                ),
                (
                    agent_home.join(".gemini/antigravity-cli/conversations"),
                    isolated_gemini.join("antigravity-cli/conversations"),
                ),
            ]
        );
        assert!(cfg.deny_read.contains(&host_gemini));

        // Defense-in-depth: if `!allow_host_auth` and `ctx.config_dir` points to host `.gemini`
        // (mismatching `state_dir`), host token files must never be bound into the overlay.
        let host_tok = host_gemini.join("antigravity-cli/antigravity-oauth-token");
        make_private_dir(host_tok.parent().unwrap());
        std::fs::write(&host_tok, b"{\"access_token\":\"ya29.host-secret\"}").unwrap();
        let leaked_ctx = LaunchContext {
            config_dir: Some(SpecPath::try_from(host_gemini.to_str().unwrap()).unwrap()),
            ..ctx
        };
        let (spec2, mut launch2) = sample_spec_and_launch(
            &root,
            vec![SpecPath::try_from(ws.to_str().unwrap()).unwrap()],
            Vec::new(),
            vec![PathPattern::try_from(format!("{}/**", host_gemini.display()).as_str()).unwrap()],
        );
        let cfg2 = plan(
            sample_profile(),
            &spec2,
            &leaked_ctx,
            &agent_home,
            false,
            &mut launch2,
        )
        .unwrap();
        assert!(
            cfg2.overlay_readonly_files.is_empty(),
            "host config_dir must never be bound when allow_host_auth is false"
        );
    }
}
