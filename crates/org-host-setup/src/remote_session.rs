//! The human CLI's private, persistent HTTPS session, kept apart from the non-secret context.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const SUBDIR_NAME: &str = ".agentic-org-cli";
const FILE_NAME: &str = "cli-remote-session.json";
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSession {
    pub server: String,
    pub tls_pin: Option<String>,
    pub instance_id: String,
    pub org_id: String,
    pub office_id: String,
    pub cookie_name: String,
    pub cookie_value: String,
    pub proof: String,
    pub idle_expires_at: String,
}

impl std::fmt::Debug for RemoteSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemoteSession { credentials: [REDACTED] }")
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.cookie_value.zeroize();
        self.proof.zeroize();
    }
}

/// Parse the separately verified fingerprint printed by `admin tls set` or a SHA-256 pin.
pub fn parse_pin(value: &str) -> Result<[u8; 32], &'static str> {
    const INVALID: &str = "TLS pin must be a SHA-256 fingerprint (64 hexadecimal digits)";
    let hex = match value.split_once(':') {
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("sha256") => rest,
        _ => value,
    };
    let mut decoded = [0u8; 32];
    let mut count = 0;
    for byte in hex.bytes() {
        if byte == b':' {
            if count == 0 || count % 2 != 0 || count == 64 {
                return Err(INVALID);
            }
            continue;
        }
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => return Err(INVALID),
        };
        let slot = decoded.get_mut(count / 2).ok_or(INVALID)?;
        *slot = if count % 2 == 0 {
            digit << 4
        } else {
            *slot | digit
        };
        count += 1;
    }
    if count != 64 || hex.as_bytes().windows(2).any(|pair| pair == b"::") {
        return Err(INVALID);
    }
    Ok(decoded)
}

pub fn canonical_pin(pin: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut canonical = String::from("sha256:");
    for byte in pin {
        write!(&mut canonical, "{byte:02x}").expect("writing to String cannot fail");
    }
    canonical
}

pub fn default_path() -> Result<PathBuf, String> {
    let path = super::cli_context::default_context_path()?;
    // The config directory (or system account home) may be traversable by other users.
    // Never chmod it; always keep the credential in a dedicated private subdirectory.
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
            "remote session directory must be private",
        ));
    }
    Ok(parent)
}

pub fn load(path: &Path) -> io::Result<Option<RemoteSession>> {
    // Absence is not a remote session; do not impose new permissions on existing local CLI users.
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
            "remote session file must be private",
        ));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "remote session file exceeds 64 KiB",
        ));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid remote session file"))
}

pub fn save(path: &Path, session: &RemoteSession) -> io::Result<()> {
    let parent = private_directory(path, true)?;
    let bytes =
        Zeroizing::new(serde_json::to_vec(session).map_err(|_| io::ErrorKind::InvalidData)?);
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    org_platform::fs::write_regular_beneath(
        parent,
        Path::new(path.file_name().ok_or(io::ErrorKind::InvalidInput)?),
        &bytes,
    )
}

pub fn remove(path: &Path) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn tls_fingerprints_normalize_and_reject_invalid_input() {
        let raw = "AB".repeat(32);
        let colon = ["AB"; 32].join(":");
        assert_eq!(parse_pin(&raw), Ok([0xab; 32]));
        assert_eq!(parse_pin(&format!("SHA256:{colon}")), Ok([0xab; 32]));
        assert_eq!(
            canonical_pin(&[0xab; 32]),
            format!("sha256:{}", "ab".repeat(32))
        );
        for malformed in [
            "",
            "00",
            &format!("{raw}:"),
            &format!("{raw}00"),
            &colon.replace(":", "::"),
            &raw.replace('B', "x"),
        ] {
            assert!(parse_pin(malformed).is_err());
        }
    }

    #[test]
    fn private_session_round_trip_and_unsafe_reads_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private").join(FILE_NAME);
        let session = RemoteSession {
            server: "https://example.invalid".into(),
            tls_pin: Some("sha256:example".into()),
            instance_id: "instance".into(),
            org_id: "org".into(),
            office_id: "office".into(),
            cookie_name: "org_session_instance".into(),
            cookie_value: "test-cookie".into(),
            proof: "test-proof".into(),
            idle_expires_at: "2030-01-01T00:00:00Z".into(),
        };
        assert!(load(&path).unwrap().is_none());
        save(&path, &session).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded.cookie_value, session.cookie_value);
        assert!(!format!("{loaded:?}").contains("test-cookie"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        remove(&path).unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"untouched").unwrap();
        symlink(&victim, &path).unwrap();
        assert!(load(&path).is_err());
        remove(&path).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    }

    #[test]
    fn world_readable_config_dir_uses_private_subdir_without_chmodding_parent() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let subdir = dir.path().join(SUBDIR_NAME);
        let path = subdir.join(FILE_NAME);
        let session = RemoteSession {
            server: "https://example.invalid".into(),
            tls_pin: Some("sha256:example".into()),
            instance_id: "instance".into(),
            org_id: "org".into(),
            office_id: "office".into(),
            cookie_name: "org_session_instance".into(),
            cookie_value: "test-cookie".into(),
            proof: "test-proof".into(),
            idle_expires_at: "2030-01-01T00:00:00Z".into(),
        };
        save(&path, &session).unwrap();
        assert_eq!(
            fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(&subdir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(load(&path).unwrap().unwrap().cookie_value, "test-cookie");

        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            load(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            save(&path, &session).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            remove(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        remove(&path).unwrap();
        assert!(!path.exists());
    }
}
