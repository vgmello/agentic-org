use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use crate::invalid;

/// A captured search path with the verified release's helpers first. No ambient lookup.
#[derive(Debug)]
pub struct SearchPath(OsString);

impl SearchPath {
    /// Drop empty/relative, unavailable, and forbidden-root entries from the captured path.
    /// Roots must include the workspace and private home, resolved to their actual paths.
    /// The pinned helper directory must be absolute, existing and outside those roots.
    pub fn new(pinned_helpers: &Path, captured: &OsStr, forbidden: &[PathBuf]) -> io::Result<Self> {
        let roots = forbidden
            .iter()
            .map(|p| p.canonicalize())
            .collect::<io::Result<Vec<_>>>()?;
        if !pinned_helpers.is_absolute() {
            return Err(invalid("the pinned helper directory must be absolute"));
        }
        let pinned = pinned_helpers.canonicalize()?;
        if !pinned.is_dir() || roots.iter().any(|root| pinned.starts_with(root)) {
            return Err(invalid(
                "the helper directory overlaps a forbidden PATH root",
            ));
        }
        let mut paths = vec![pinned];
        for entry in std::env::split_paths(captured) {
            if !entry.is_absolute() {
                continue;
            }
            if let Ok(real) = entry.canonicalize() {
                if real.is_dir()
                    && !roots.iter().any(|root| real.starts_with(root))
                    && !paths.contains(&real)
                {
                    paths.push(real);
                }
            }
        }
        std::env::join_paths(paths)
            .map(Self)
            .map_err(|_| invalid("invalid search path"))
    }
}

/// An explicit environment. Debug never reveals values (which may hold run credentials).
pub struct Environment(pub(crate) BTreeMap<OsString, OsString>);

impl std::fmt::Debug for Environment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Environment")
            .field("names", &self.0.keys())
            .finish()
    }
}

impl Environment {
    /// Build from captured login/service data only. No server environment is inherited.
    /// Only HOME, LANG, USER, LOGNAME, SHELL, TERM, TMPDIR, RUSTUP_HOME, CARGO_HOME,
    /// CARGO_TARGET_DIR, CARGO_INCREMENTAL and CARGO_NET_OFFLINE are accepted here.
    pub fn new(path: SearchPath, captured: &[(OsString, OsString)]) -> io::Result<Self> {
        let mut result = Self(BTreeMap::new());
        result.0.insert("PATH".into(), path.0);
        for (name, value) in captured {
            if !matches!(
                name.to_str(),
                Some(
                    "HOME"
                        | "LANG"
                        | "USER"
                        | "LOGNAME"
                        | "SHELL"
                        | "TERM"
                        | "TMPDIR"
                        | "RUSTUP_HOME"
                        | "CARGO_HOME"
                        | "CARGO_TARGET_DIR"
                        | "CARGO_INCREMENTAL"
                        | "CARGO_NET_OFFLINE"
                )
            ) {
                return Err(invalid("name is not in the captured environment allowlist"));
            }
            result.insert(name.clone(), value.clone())?;
        }
        Ok(result)
    }

    /// Add caller-owned context values. This crate validates names, never their domain meaning.
    /// `ORG_*` identity/binding values, the exact documented `AGENT_OS_*` session context names
    /// (never `AGENT_OS_SESSION_MARK`), `GH_CONFIG_DIR`, and the precise git config mechanism are
    /// allowed. The session mark is installed only by the recorded-spawn path.
    pub fn with_context(mut self, context: &[(OsString, OsString)]) -> io::Result<Self> {
        for (name, value) in context {
            let name_text = name
                .to_str()
                .ok_or_else(|| invalid("invalid context variable name"))?;
            let git = matches!(
                name_text,
                "GIT_CONFIG_NOSYSTEM"
                    | "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_COUNT"
                    | "GIT_AUTHOR_NAME"
                    | "GIT_AUTHOR_EMAIL"
                    | "GIT_COMMITTER_NAME"
                    | "GIT_COMMITTER_EMAIL"
            ) || indexed(name_text, "GIT_CONFIG_KEY_")
                || indexed(name_text, "GIT_CONFIG_VALUE_");
            let agent_os = matches!(
                name_text,
                "AGENT_OS_SOCKET"
                    | "AGENT_OS_SESSION_TOKEN"
                    | "AGENT_OS_BINDING_FILE"
                    | "AGENT_OS_FORMAT"
                    | "AGENT_OS_ORG"
                    | "AGENT_OS_OFFICE"
                    | "AGENT_OS_AGENT_ID"
                    | "AGENT_OS_SESSION_ID"
                    | "AGENT_OS_PROJECT"
                    | "AGENT_OS_TASK"
            );
            if !is_context_name(name)
                || name_text == "ORG_SESSION_MARK"
                || (name_text.starts_with("AGENT_OS_") && !agent_os)
                || (name_text.starts_with("GIT_") && !git)
            {
                return Err(invalid("name is not in the context environment allowlist"));
            }
            self.insert(name.clone(), value.clone())?;
        }
        Ok(self)
    }

    /// Probes reject the whole context namespace, including names that are not
    /// admitted by the more precise caller-context allowlist above.
    pub(crate) fn carries_context(&self) -> bool {
        self.0.keys().any(|name| is_context_name(name))
    }

    /// Apply the mapper-owned policy; collisions are errors even for equal values.
    pub(crate) fn with_additions(
        mut self,
        additions: &[(OsString, OsString)],
        allowed: &[&str],
    ) -> io::Result<Self> {
        for (name, value) in additions {
            if !name.to_str().is_some_and(|name| allowed.contains(&name)) {
                return Err(invalid("unreviewed runtime environment switch"));
            }
            self.insert(name.clone(), value.clone())?;
        }
        Ok(self)
    }

    /// Apply adapter-declared runtime auth variables at the `runtime` mapping boundary.
    /// Generic `Environment` holds no vendor names; every name must be declared by the
    /// adapter's plan and must not collide with reserved, context, or loader-injection names.
    pub(crate) fn with_declared_auth(
        mut self,
        auth: &[(OsString, OsString)],
        declared: &[&str],
    ) -> io::Result<Self> {
        for (name, value) in auth {
            let name_text = name
                .to_str()
                .ok_or_else(|| invalid("invalid runtime auth variable name"))?;
            if !declared.contains(&name_text) || is_forbidden_auth_name(name, name_text) {
                return Err(invalid(
                    "name is not declared or allowed as a runtime auth variable",
                ));
            }
            self.insert(name.clone(), value.clone())?;
        }
        Ok(self)
    }

    pub(crate) fn insert(&mut self, name: OsString, value: OsString) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let bytes = name.as_bytes();
        if bytes.is_empty()
            || !bytes
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
            || bytes[0].is_ascii_digit()
            || value.as_bytes().contains(&0)
        {
            return Err(invalid("invalid environment name or value"));
        }
        if self.0.contains_key(&name) {
            return Err(invalid("environment name collision"));
        }
        self.0.insert(name, value);
        Ok(())
    }
}

fn is_context_name(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"ORG_")
        || name.starts_with(b"AGENT_OS_")
        || name.starts_with(b"GIT_CONFIG_")
        || matches!(
            name,
            b"GIT_AUTHOR_NAME"
                | b"GIT_AUTHOR_EMAIL"
                | b"GIT_COMMITTER_NAME"
                | b"GIT_COMMITTER_EMAIL"
                | b"GH_CONFIG_DIR"
        )
}

fn is_forbidden_auth_name(raw: &OsStr, name: &str) -> bool {
    is_context_name(raw)
        || matches!(
            name,
            "PATH"
                | "HOME"
                | "LANG"
                | "USER"
                | "LOGNAME"
                | "SHELL"
                | "TERM"
                | "TMPDIR"
                | "RUSTUP_HOME"
                | "CARGO_HOME"
                | "CARGO_TARGET_DIR"
                | "CARGO_INCREMENTAL"
                | "CARGO_NET_OFFLINE"
                | "NODE_OPTIONS"
                | "BASH_ENV"
                | "ENV"
                | "PYTHONSTARTUP"
                | "SSH_AUTH_SOCK"
        )
        || name.starts_with("LD_")
        || name.starts_with("DYLD_")
}

fn indexed(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_target_dir_is_in_captured_allowlist_and_forbidden_as_auth_var() {
        let dir = tempfile::tempdir().unwrap();
        let helpers = dir.path().join("helpers");
        std::fs::create_dir_all(&helpers).unwrap();
        let path = SearchPath::new(&helpers, OsStr::new("/usr/bin"), &[]).unwrap();
        let captured = vec![
            (
                OsString::from("CARGO_HOME"),
                OsString::from("/tmp/agent/cargo"),
            ),
            (
                OsString::from("CARGO_TARGET_DIR"),
                OsString::from("/tmp/agent/target"),
            ),
            (OsString::from("CARGO_INCREMENTAL"), OsString::from("0")),
            (OsString::from("CARGO_NET_OFFLINE"), OsString::from("true")),
        ];
        let env = Environment::new(path, &captured).expect("CARGO_TARGET_DIR allowed");
        assert!(env.0.contains_key(OsStr::new("CARGO_TARGET_DIR")));
        assert_eq!(
            env.0.get(OsStr::new("CARGO_INCREMENTAL")),
            Some(&OsString::from("0"))
        );
        assert!(is_forbidden_auth_name(
            OsStr::new("CARGO_TARGET_DIR"),
            "CARGO_TARGET_DIR"
        ));
        assert!(is_forbidden_auth_name(
            OsStr::new("CARGO_INCREMENTAL"),
            "CARGO_INCREMENTAL"
        ));
    }
}
