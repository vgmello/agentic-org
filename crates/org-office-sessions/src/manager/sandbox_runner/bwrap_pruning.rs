//! Linux `bwrap` absent-path deny pruning and concrete directory normalization (`TASK-144`,
//! `TASK-163`, `TASK-190`, `TASK-333.92`, `TASK-333.93`, `TASK-333.94`), co-located inside the
//! `sandbox_runner` local confinement adapter.

use std::path::{Path, PathBuf};

use org_agent_runtime::{
    PathPattern, PermissionMode, PermissionPolicy, RuleScope, RuntimeHostProfile, SandboxSpec,
    SessionSpec,
};

pub(super) fn is_linux_bwrap_sandbox(sandbox_enabled: bool, profile: RuntimeHostProfile) -> bool {
    sandbox_enabled
        && profile.uses_mount_mask_sandbox
        && !org_platform::confinement::unix_socket_path_filter_supported()
}

pub(crate) fn apply_linux_bwrap_pruning(spec: &mut SessionSpec, narrow_policy: bool) {
    // Keep `preset_cfg.policy.deny` 100% complete in `SessionManager` (enforced by
    // `decide_escalation_with_roots` on approval-bridge runtimes), while pruning absent concrete
    // paths from Linux `bwrap` `spec.sandbox` and `spec.policy.deny` so mount-mask sandboxes
    // (Claude `@anthropic-ai/sandbox-runtime` and Codex Linux `bwrap`) never fail mount setup or
    // materialize permanent 0-byte `0444` files on the host (`TASK-144`, `TASK-333.92`).
    if prune_nonexistent_bwrap_denies(&mut spec.sandbox, &mut spec.policy) && narrow_policy {
        // Pin approval-bridge mediation explicitly whenever any policy deny rule is pruned on
        // runtimes whose native approval bridge mediates tool calls (Claude): never rely on
        // `capabilities().enforces_deny_rules` or surviving deny count to clear
        // `permissions.allow` or downgrade `AcceptEdits -> Ask`.
        spec.policy.allow.clear();
        if spec.permission_mode == PermissionMode::AcceptEdits {
            spec.permission_mode = PermissionMode::Ask;
        }
    }
}

#[cfg(test)]
pub(crate) fn apply_linux_claude_bwrap_pruning(spec: &mut SessionSpec) {
    apply_linux_bwrap_pruning(spec, true);
}

/// `raw` without its trailing directory glob: any run of `/**` (a malformed `dir/**/**`
/// included, `TASK-190`), or else one `/*`.
fn strip_dir_glob_suffix(raw: &str) -> &str {
    let mut stripped = raw;
    while let Some(shorter) = stripped.strip_suffix("/**") {
        stripped = shorter;
    }
    if stripped.len() == raw.len() {
        return raw.strip_suffix("/*").unwrap_or(raw);
    }
    stripped
}

pub(crate) fn pattern_exists_for_bwrap(pat: &PathPattern) -> bool {
    let raw = pat.as_str();
    let stripped = strip_dir_glob_suffix(raw);
    let prefix = if stripped.is_empty() { "/" } else { stripped };
    if prefix.contains('*') || prefix.contains('?') || prefix.contains('[') {
        return true;
    }
    std::fs::symlink_metadata(prefix).is_ok()
}

/// Normalizes a concrete existing deny pattern for Linux `bwrap`:
/// 1. Strips trailing `/**` or `/*` when the target exists as a real directory (not a leaf
///    symlink) so `bwrap` masks `--tmpfs <dir>` atomically at the directory boundary instead of
///    traversing inside `<dir>` and following symlinks (such as a sibling agent's `.cargo/registry`
///    or `.rustup`, `TASK-163`, `TASK-190`).
/// 2. Canonicalizes ONLY the parent directory (`parent.canonicalize().join(file_name)`) — never
///    the leaf itself — so Linux `bwrap` never fails bind-mounting through a symlinked ancestor
///    (such as `/var/run -> /run` for `/var/run/docker.sock` and `/var/run/dbus/system_bus_socket`,
///    `TASK-333.93`) while keeping leaf symlinks unfollowed (`TASK-204`).
fn normalize_bwrap_concrete_pattern(pat: &PathPattern) -> (PathPattern, bool) {
    let raw = pat.as_str();
    let stripped = strip_dir_glob_suffix(raw);
    let had_dir_glob = stripped.len() != raw.len();
    if stripped.is_empty()
        || stripped.contains('*')
        || stripped.contains('?')
        || stripped.contains('[')
    {
        return (pat.clone(), false);
    }
    let Ok(meta) = std::fs::symlink_metadata(stripped) else {
        return (pat.clone(), false);
    };
    let suffix = if had_dir_glob && !meta.file_type().is_dir() {
        &raw[stripped.len()..]
    } else {
        ""
    };
    let path = std::path::Path::new(stripped);
    let resolved_base = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .ok()
            .map(|canon_parent| canon_parent.join(name))
            .filter(|joined| joined.to_str().is_some())
            .unwrap_or_else(|| path.to_path_buf()),
        _ => path.to_path_buf(),
    };
    let Some(base_str) = resolved_base.to_str() else {
        return (pat.clone(), false);
    };
    let candidate = format!("{base_str}{suffix}");
    if candidate == raw {
        return (pat.clone(), false);
    }
    if let Ok(normalized) = PathPattern::try_from(candidate.as_str()) {
        return (normalized, true);
    }
    (pat.clone(), false)
}

fn dedup_preserve_order<T: PartialEq>(items: &mut Vec<T>) {
    let mut out = Vec::with_capacity(items.len());
    for item in std::mem::take(items) {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    *items = out;
}

fn is_concrete_bwrap_path(raw: &str) -> bool {
    !raw.is_empty() && !raw.contains('*') && !raw.contains('?') && !raw.contains('[')
}

/// Collects concrete, non-root paths that exist on disk as real directories (never symlinks,
/// via `symlink_metadata`). `bwrap` masks a real denied directory with an empty read-only mount
/// covering its entire subtree; attempting to also bind-mount a strict descendant underneath
/// that masked directory fails with `Can't mkdir parents ...: Read-only file system`
/// (`TASK-333.94`).
fn collect_real_denied_dirs(patterns: &[PathPattern]) -> Vec<PathBuf> {
    patterns
        .iter()
        .filter_map(|pat| {
            let raw = pat.as_str();
            if !is_concrete_bwrap_path(raw) {
                return None;
            }
            let path = Path::new(raw);
            if path == Path::new("/") {
                return None;
            }
            std::fs::symlink_metadata(path)
                .ok()
                .filter(|m| m.file_type().is_dir())
                .map(|_| path.to_path_buf())
        })
        .collect()
}

/// Drops concrete paths in `patterns` that are strict descendants of any real directory in
/// `covering_dirs` (`Path::starts_with` is component-aware, so sibling prefixes like
/// `/home/.gemini-other` vs `/home/.gemini` are never collapsed).
fn collapse_covered_descendants(patterns: &mut Vec<PathPattern>, covering_dirs: &[PathBuf]) {
    if covering_dirs.is_empty() {
        return;
    }
    patterns.retain(|pat| {
        let raw = pat.as_str();
        if !is_concrete_bwrap_path(raw) {
            return true;
        }
        let path = Path::new(raw);
        !covering_dirs
            .iter()
            .any(|anc| path != anc.as_path() && path.starts_with(anc))
    });
}

/// Drops `policy.deny` `RuleScope::Path` concrete entries that are strict descendants of a real
/// denied directory rule in `policy.deny` covering the same (or wildcard `*`) tool, so runtimes
/// that also translate `policy.deny` into `bwrap` mounts (Codex) never re-introduce collapsed
/// descendants underneath an empty read-only directory mask (`TASK-333.94`).
fn collapse_covered_policy_denies(policy: &mut PermissionPolicy) {
    let covering: Vec<(String, PathBuf)> = policy
        .deny
        .iter()
        .filter_map(|rule| {
            let RuleScope::Path(pat) = &rule.scope else {
                return None;
            };
            let raw = pat.as_str();
            if !is_concrete_bwrap_path(raw) {
                return None;
            }
            let path = Path::new(raw);
            if path == Path::new("/") {
                return None;
            }
            std::fs::symlink_metadata(path)
                .ok()
                .filter(|m| m.file_type().is_dir())
                .map(|_| (rule.tool.as_str().to_owned(), path.to_path_buf()))
        })
        .collect();
    if covering.is_empty() {
        return;
    }
    policy.deny.retain(|rule| {
        let RuleScope::Path(pat) = &rule.scope else {
            return true;
        };
        let raw = pat.as_str();
        if !is_concrete_bwrap_path(raw) {
            return true;
        }
        let path = Path::new(raw);
        let tool = rule.tool.as_str();
        !covering.iter().any(|(anc_tool, anc_path)| {
            (anc_tool == "*" || anc_tool == tool)
                && path != anc_path.as_path()
                && path.starts_with(anc_path)
        })
    });
}

/// Drops non-existent concrete paths from Linux `bwrap` `sandbox.deny_read`, `sandbox.deny_write`,
/// and `policy.deny` `RuleScope::Path` entries (`TASK-144`), normalizes concrete existing
/// directory globs (`dir/**` -> `dir`) and symlinked ancestor directories (`/var/run/docker.sock`
/// -> `/run/docker.sock`, `TASK-163`, `TASK-190`, `TASK-333.93`) without following leaf symlinks,
/// deduplicates the resulting lists, and collapses strict concrete descendants already covered
/// by a real denied ancestor directory in `sandbox.deny_read`, `sandbox.deny_write`, and
/// `policy.deny` (`TASK-333.94`). Returns `true` if any `policy.deny` rule was pruned,
/// normalized, or collapsed. Callers must leave `preset_cfg.policy.deny` untouched so
/// `SessionManager`'s approval bridge (`decide_escalation_with_roots`) retains 100% coverage of
/// absent/future and glob paths.
pub(crate) fn prune_nonexistent_bwrap_denies(
    sandbox: &mut SandboxSpec,
    policy: &mut PermissionPolicy,
) -> bool {
    sandbox.deny_read.retain(pattern_exists_for_bwrap);
    for pat in &mut sandbox.deny_read {
        let (norm, _) = normalize_bwrap_concrete_pattern(pat);
        *pat = norm;
    }
    dedup_preserve_order(&mut sandbox.deny_read);
    let deny_read_dirs = collect_real_denied_dirs(&sandbox.deny_read);
    collapse_covered_descendants(&mut sandbox.deny_read, &deny_read_dirs);

    sandbox.deny_write.retain(pattern_exists_for_bwrap);
    for pat in &mut sandbox.deny_write {
        let (norm, _) = normalize_bwrap_concrete_pattern(pat);
        *pat = norm;
    }
    dedup_preserve_order(&mut sandbox.deny_write);
    let mut deny_write_covering = deny_read_dirs;
    deny_write_covering.extend(collect_real_denied_dirs(&sandbox.deny_write));
    collapse_covered_descendants(&mut sandbox.deny_write, &deny_write_covering);

    let before = policy.deny.len();
    policy.deny.retain(|rule| match &rule.scope {
        RuleScope::Path(pat) => pattern_exists_for_bwrap(pat),
        _ => true,
    });
    let mut modified = policy.deny.len() < before;
    for rule in &mut policy.deny {
        if let RuleScope::Path(pat) = &mut rule.scope {
            let (norm, changed) = normalize_bwrap_concrete_pattern(pat);
            if changed {
                *pat = norm;
                modified = true;
            }
        }
    }
    let after_norm = policy.deny.len();
    dedup_preserve_order(&mut policy.deny);
    collapse_covered_policy_denies(policy);
    if policy.deny.len() < after_norm {
        modified = true;
    }
    modified
}
