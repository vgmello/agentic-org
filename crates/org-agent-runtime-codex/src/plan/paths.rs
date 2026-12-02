//! Whether one path is the same as or under another, as Codex's sandbox sees them: on macOS
//! `/var`, `/tmp` and `/etc` are symlinks into `/private`, so a write grant and a deny can
//! overlap through an alias that the literal paths don't show.

use std::{collections::BTreeMap, path::Path};

fn canonicalize_os_alias(path: &str, is_macos: bool) -> std::borrow::Cow<'_, str> {
    if !is_macos {
        return std::borrow::Cow::Borrowed(path);
    }
    for (alias_prefix, private_prefix) in [
        ("/var", "/private/var"),
        ("/tmp", "/private/tmp"),
        ("/etc", "/private/etc"),
    ] {
        if path == alias_prefix {
            return std::borrow::Cow::Borrowed(private_prefix);
        }
        if let Some(rest) = path.strip_prefix(alias_prefix) {
            if rest.starts_with('/') {
                return std::borrow::Cow::Owned(format!("{private_prefix}{rest}"));
            }
        }
    }
    std::borrow::Cow::Borrowed(path)
}

fn path_is_same_or_under_literal(path: &str, base: &str) -> bool {
    let p = path.trim_end_matches('/');
    let b = base.trim_end_matches('/');
    if b.is_empty() {
        return true;
    }
    p == b || p.starts_with(&format!("{b}/"))
}

fn path_is_same_or_under_for_os(path: &str, base: &str, is_macos: bool) -> bool {
    let p = canonicalize_os_alias(path.trim_end_matches('/'), is_macos);
    let b = canonicalize_os_alias(base.trim_end_matches('/'), is_macos);
    if b.is_empty() {
        return true;
    }
    p.as_ref() == b.as_ref() || p.starts_with(&format!("{b}/"))
}

pub(super) fn path_is_same_or_under(path: &str, base: &str) -> bool {
    path_is_same_or_under_for_os(
        path,
        base,
        org_platform::fs::has_macos_private_root_aliases(),
    )
}

fn paths_overlap_via_alias_only_for_os(path: &str, base: &str, is_macos: bool) -> bool {
    if !is_macos {
        return false;
    }
    let same_or_under = path_is_same_or_under_for_os(path, base, true)
        || path_is_same_or_under_for_os(base, path, true);
    let literal =
        path_is_same_or_under_literal(path, base) || path_is_same_or_under_literal(base, path);
    same_or_under && !literal
}

pub(super) fn paths_overlap_via_alias_only(path: &str, base: &str) -> bool {
    paths_overlap_via_alias_only_for_os(
        path,
        base,
        org_platform::fs::has_macos_private_root_aliases(),
    )
}

pub(super) fn consolidate_system_socket_denies(entries: &mut BTreeMap<String, &'static str>) {
    let writable_roots: Vec<_> = entries
        .iter()
        .filter(|(_, access)| **access == "write")
        .map(|(path, _)| Path::new(path))
        .collect();
    if org_platform::fs::system_run_alias_is_read_only(&writable_roots) {
        remove_duplicate_system_socket_denies(entries);
    }
}

fn remove_duplicate_system_socket_denies(entries: &mut BTreeMap<String, &'static str>) {
    // Only remove a second spelling of a deny that stays in the final profile.
    for (alias, canonical) in [
        (
            "/var/run/dbus/system_bus_socket",
            "/run/dbus/system_bus_socket",
        ),
        ("/var/run/docker.sock", "/run/docker.sock"),
    ] {
        if entries.get(alias) == Some(&"none") && entries.get(canonical) == Some(&"none") {
            entries.remove(alias);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        consolidate_system_socket_denies, path_is_same_or_under_for_os,
        paths_overlap_via_alias_only_for_os, remove_duplicate_system_socket_denies, BTreeMap,
    };

    #[test]
    fn consolidating_fixed_socket_aliases_requires_the_equivalent_deny() {
        let mut entries = BTreeMap::from([
            ("/var/run/docker.sock".into(), "none"),
            ("/run/docker.sock".into(), "none"),
            ("/var/run/dbus/system_bus_socket".into(), "none"),
            ("/run/dbus/system_bus_socket".into(), "read"),
            ("/var/run/separate".into(), "none"),
        ]);
        remove_duplicate_system_socket_denies(&mut entries);
        assert_eq!(entries.get("/run/docker.sock"), Some(&"none"));
        assert!(!entries.contains_key("/var/run/docker.sock"));
        assert_eq!(
            entries.get("/var/run/dbus/system_bus_socket"),
            Some(&"none")
        );
        assert_eq!(entries.get("/var/run/separate"), Some(&"none"));
    }

    #[test]
    fn a_writable_ancestor_keeps_both_socket_denies() {
        let mut entries = BTreeMap::from([
            ("/var".into(), "write"),
            ("/var/run/docker.sock".into(), "none"),
            ("/run/docker.sock".into(), "none"),
        ]);
        let original = entries.clone();
        consolidate_system_socket_denies(&mut entries);
        assert_eq!(entries, original);
    }

    #[test]
    fn linux_keeps_var_and_private_var_disjoint_while_macos_detects_alias_overlap() {
        // On Linux, `/var/lib/agent/work` and `/private/var/lib/agent` are distinct directories.
        assert!(!path_is_same_or_under_for_os(
            "/var/lib/agent/work",
            "/private/var/lib/agent",
            false
        ));
        assert!(!paths_overlap_via_alias_only_for_os(
            "/var/lib/agent/work",
            "/private/var/lib/agent",
            false
        ));
        assert!(!path_is_same_or_under_for_os(
            "/var/nested",
            "/private",
            false
        ));

        // On macOS, `/var` aliases `/private/var`, so both containment and alias overlap fire.
        assert!(path_is_same_or_under_for_os(
            "/var/lib/agent/work",
            "/private/var/lib/agent",
            true
        ));
        assert!(paths_overlap_via_alias_only_for_os(
            "/var/lib/agent/work",
            "/private/var/lib/agent",
            true
        ));
        assert!(path_is_same_or_under_for_os(
            "/var/nested",
            "/private",
            true
        ));
        assert!(path_is_same_or_under_for_os(
            "/private/var/tmp/run-1",
            "/private",
            true
        ));
    }
}
