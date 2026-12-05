//! The human CLI's private, persistent local `host.sock` session store, kept apart from the
//! non-secret CLI context (`TASK-462`).
//!
//! Uses the same private `0700` subdirectory (`.agentic-org-cli`) and `0600` regular-file
//! invariants as [`crate::remote_session`], keyed by `instance_id` so signing in to one local
//! instance does not overwrite another.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const SUBDIR_NAME: &str = ".agentic-org-cli";
const FILE_NAME: &str = "cli-local-session.json";
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSession {
    pub instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    pub account: String,
    pub token: String,
    pub idle_expires_at_ms: u64,
}

impl std::fmt::Debug for LocalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalSession { credentials: [REDACTED] }")
    }
}

impl Drop for LocalSession {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalSessionStore {
    sessions: BTreeMap<String, LocalSession>,
}

impl std::fmt::Debug for LocalSessionStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalSessionStore { credentials: [REDACTED] }")
    }
}

pub fn default_path() -> Result<PathBuf, String> {
    let path = super::cli_context::default_context_path()?;
    Ok(path.with_file_name(SUBDIR_NAME).join(FILE_NAME))
}

fn private_directory(path: &Path, create: bool) -> io::Result<&Path> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir()
        || metadata.uid() != org_platform::fs::effective_uid()?
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "local session directory must be private",
        ));
    }
    Ok(parent)
}

fn load_store(path: &Path) -> io::Result<Option<LocalSessionStore>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => (),
    }
    let parent = match private_directory(path, false) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let file = match org_platform::fs::open_regular_beneath(
        parent,
        Path::new(path.file_name().ok_or(io::ErrorKind::InvalidInput)?),
    ) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if metadata.uid() != org_platform::fs::effective_uid()?
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "local session file must be private",
        ));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "local session file exceeds 64 KiB",
        ));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid local session file"))
}

fn save_store(path: &Path, store: &LocalSessionStore) -> io::Result<()> {
    let parent = private_directory(path, true)?;
    let bytes =
        Zeroizing::new(serde_json::to_vec(store).map_err(|_| io::ErrorKind::InvalidData)?);
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    org_platform::fs::write_regular_beneath(
        parent,
        Path::new(path.file_name().ok_or(io::ErrorKind::InvalidInput)?),
        &bytes,
    )
}

fn remove_file_checked(path: &Path) -> io::Result<()> {
    if matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    match private_directory(path, false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(_) => (),
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn load_for_instance(path: &Path, instance_id: &str) -> io::Result<Option<LocalSession>> {
    let Some(mut store) = load_store(path)? else {
        return Ok(None);
    };
    Ok(store.sessions.remove(instance_id))
}

pub fn save_entry(path: &Path, entry: LocalSession) -> io::Result<Option<LocalSession>> {
    let mut store = load_store(path)?.unwrap_or_default();
    let replaced = store.sessions.insert(entry.instance_id.clone(), entry);
    save_store(path, &store)?;
    Ok(replaced)
}

pub fn remove_for_instance(path: &Path, instance_id: &str) -> io::Result<Option<LocalSession>> {
    let Some(mut store) = load_store(path)? else {
        return Ok(None);
    };
    let removed = store.sessions.remove(instance_id);
    if removed.is_some() {
        if store.sessions.is_empty() {
            remove_file_checked(path)?;
        } else {
            save_store(path, &store)?;
        }
    }
    Ok(removed)
}

pub fn remove_all(path: &Path) -> io::Result<Vec<LocalSession>> {
    let removed = match load_store(path) {
        Ok(Some(store)) => store.sessions.into_values().collect(),
        Ok(None) => Vec::new(),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => Vec::new(),
        Err(err) => return Err(err),
    };
    remove_file_checked(path)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn sample(instance: &str, name: Option<&str>, token: &str) -> LocalSession {
        LocalSession {
            instance_id: instance.into(),
            instance_name: name.map(str::to_owned),
            account: "account-1".into(),
            token: token.into(),
            idle_expires_at_ms: 1_900_000_000_000,
        }
    }

    #[test]
    fn private_local_session_round_trip_multi_instance_and_refusals() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let subdir = dir.path().join(SUBDIR_NAME);
        let path = subdir.join(FILE_NAME);

        assert!(load_for_instance(&path, "inst-a").unwrap().is_none());
        assert!(save_entry(&path, sample("inst-a", None, "secret-token-a"))
            .unwrap()
            .is_none());
        assert!(
            save_entry(&path, sample("inst-b", Some("lab"), "secret-token-b"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            fs::metadata(&subdir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let a = load_for_instance(&path, "inst-a").unwrap().unwrap();
        assert_eq!(a.token, "secret-token-a");
        assert!(!format!("{a:?}").contains("secret-token-a"));
        let b = load_for_instance(&path, "inst-b").unwrap().unwrap();
        assert_eq!(b.token, "secret-token-b");
        assert_eq!(b.instance_name.as_deref(), Some("lab"));

        let replaced = save_entry(&path, sample("inst-a", None, "secret-token-a2"))
            .unwrap()
            .unwrap();
        assert_eq!(replaced.token, "secret-token-a");
        assert_eq!(
            load_for_instance(&path, "inst-a").unwrap().unwrap().token,
            "secret-token-a2"
        );

        // Wrong file / directory permissions fail closed.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load_for_instance(&path, "inst-a").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            load_for_instance(&path, "inst-a").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o700)).unwrap();

        // Removing one entry preserves the other; removing the last removes the file.
        let gone_a = remove_for_instance(&path, "inst-a").unwrap().unwrap();
        assert_eq!(gone_a.token, "secret-token-a2");
        assert!(path.exists());
        assert!(load_for_instance(&path, "inst-a").unwrap().is_none());
        assert!(load_for_instance(&path, "inst-b").unwrap().is_some());

        let all = remove_all(&path).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].instance_id, "inst-b");
        assert!(!path.exists());

        // Symlink refusal never touches target.
        let victim = dir.path().join("victim");
        fs::write(&victim, b"untouched").unwrap();
        symlink(&victim, &path).unwrap();
        assert!(load_for_instance(&path, "inst-a").is_err());
        remove_all(&path).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"untouched");

        // Oversized file fails closed.
        let huge = vec![b' '; (MAX_BYTES as usize) + 1];
        fs::write(&path, &huge).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            load_for_instance(&path, "inst-a").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
