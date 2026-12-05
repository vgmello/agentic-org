//! Encrypted vault custody for the organization's GitHub agent account (`ADR-0051`).
//!
//! Persists `<office.folder()>/github/agent.json` with exact version 1, mode `0600`, `O_NOFOLLOW`
//! opens, owner-only ancestor checks, atomic writes, and AES-256-GCM wrapping under
//! `org_pki::wrap::KeyClass::CodeHostCredential` bound to `(organization_id, office_id, "agent")`.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use org_office::Office;
use org_pki::wrap::{
    derive_wrapping_key, unwrap_code_host_credential, wrap_code_host_credential,
    CodeHostCredentialBinding, KeyClass,
};
use org_proto::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub(crate) const VAULT_RECORD_VERSION: u32 = 1;
pub(crate) const GITHUB_DIR_NAME: &str = "github";
pub(crate) const AGENT_FILE_NAME: &str = "agent.json";
const ACCOUNT_BINDING_AGENT: &str = "agent";
const MAX_VAULT_FILE_BYTES: u64 = 16 * 1024;
const MAX_TOKEN_BYTES: usize = 2048;

/// Non-secret metadata for a connected GitHub agent account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentAccountMetadata {
    pub(crate) login: String,
    pub(crate) github_user_id: u64,
    pub(crate) connected_at: String,
}

#[derive(Serialize, Deserialize)]
struct StoredAgentAccount {
    version: u32,
    organization_id: String,
    office_id: String,
    login: String,
    github_user_id: u64,
    connected_at: String,
    wrapped_token_b64: String,
}

pub(crate) fn agent_vault_dir(office: &Office) -> PathBuf {
    office.folder().join(GITHUB_DIR_NAME)
}

#[cfg(test)]
pub(crate) fn agent_vault_path(office: &Office) -> PathBuf {
    agent_vault_dir(office).join(AGENT_FILE_NAME)
}

fn effective_uid_or_err() -> Result<u32, ApiError> {
    org_platform::fs::effective_uid().map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "GitHub credential vault is unsupported on this platform",
        )
    })
}

fn derive_code_host_wrapping_key(office: &Office) -> Result<Zeroizing<[u8; 32]>, ApiError> {
    let Some(master) = office.secrets_key() else {
        return Err(ApiError::new(
            ErrorCode::Unavailable,
            "office secrets key unavailable; cannot store or unwrap GitHub agent credentials",
        ));
    };
    derive_wrapping_key(master.expose_bytes(), KeyClass::CodeHostCredential).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not derive office code-host credential wrapping key",
        )
    })
}

fn ensure_owner_only_vault_dir(office: &Office) -> Result<PathBuf, ApiError> {
    let uid = effective_uid_or_err()?;
    let github_dir = agent_vault_dir(office);
    org_platform::fs::set_owner_only_dir(office.folder()).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "office folder failed owner-only verification",
        )
    })?;
    org_platform::fs::create_owner_only_dir_all(&github_dir)
        .and_then(|()| org_platform::fs::set_owner_only_dir(&github_dir))
        .map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not prepare owner-only office github directory",
            )
        })?;
    org_platform::fs::verify_owner_only_ancestors(&github_dir, office.folder(), uid).map_err(
        |_| {
            ApiError::new(
                ErrorCode::StorageError,
                "office github directory hierarchy failed owner-only verification",
            )
        },
    )?;
    fs::canonicalize(&github_dir).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not resolve office github directory",
        )
    })
}

fn validate_token(raw: &str) -> Result<Zeroizing<String>, ApiError> {
    if raw.is_empty()
        || raw.len() > MAX_TOKEN_BYTES
        || !raw
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "GitHub token is empty, too long, or contains disallowed characters",
        ));
    }
    Ok(Zeroizing::new(raw.to_owned()))
}

fn validate_login(login: &str) -> Result<(), ApiError> {
    let valid = !login.is_empty()
        && login.len() <= 64
        && !login.starts_with('-')
        && !login.ends_with('-')
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if !valid {
        return Err(ApiError::new(
            ErrorCode::StorageError,
            "stored GitHub login metadata is invalid",
        ));
    }
    Ok(())
}

fn read_verified_envelope(office: &Office) -> Result<Option<StoredAgentAccount>, ApiError> {
    let github_dir = agent_vault_dir(office);
    match fs::symlink_metadata(&github_dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "office github directory must be a real directory (never a symlink)",
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "could not inspect office github directory",
            ));
        }
    }
    let record_path = github_dir.join(AGENT_FILE_NAME);
    match fs::symlink_metadata(&record_path) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "could not inspect office GitHub agent credential",
            ));
        }
    }
    let uid = effective_uid_or_err()?;
    org_platform::fs::verify_owner_only_ancestors(&github_dir, office.folder(), uid).map_err(
        |_| {
            ApiError::new(
                ErrorCode::StorageError,
                "office github directory hierarchy failed owner-only verification",
            )
        },
    )?;
    let verified_path = org_platform::fs::verify_owner_only_file(&record_path, uid, false)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "office GitHub agent credential failed owner-only verification",
            )
        })?;
    let file = org_platform::fs::open_nofollow_ro(&verified_path).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not open office GitHub agent credential",
        )
    })?;
    let meta = file.metadata().map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not inspect opened office GitHub agent credential",
        )
    })?;
    if !meta.is_file() {
        return Err(ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential must be a regular file",
        ));
    }
    let mut raw = Vec::new();
    file.take(MAX_VAULT_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not read office GitHub agent credential",
            )
        })?;
    if raw.len() as u64 > MAX_VAULT_FILE_BYTES {
        return Err(ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential exceeds maximum size",
        ));
    }
    let record: StoredAgentAccount = serde_json::from_slice(&raw).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "malformed office GitHub agent credential file",
        )
    })?;
    let info = office.info();
    if record.version != VAULT_RECORD_VERSION
        || record.organization_id != info.org_id
        || record.office_id != info.office_id
        || record.github_user_id == 0
        || record.wrapped_token_b64.is_empty()
    {
        return Err(ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential version or binding metadata mismatch",
        ));
    }
    validate_login(&record.login)?;
    Ok(Some(record))
}

/// Encrypts and atomically stores the organization's GitHub agent credential at
/// `<office.folder()>/github/agent.json`.
pub(crate) fn store_agent_token(
    office: &Office,
    login: &str,
    github_user_id: u64,
    connected_at: &str,
    token: &str,
) -> Result<(), ApiError> {
    validate_login(login)?;
    if github_user_id == 0 {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "GitHub user id must be non-zero",
        ));
    }
    let token = validate_token(token)?;
    let key = derive_code_host_wrapping_key(office)?;
    let info = office.info();
    let binding = CodeHostCredentialBinding {
        organization_id: &info.org_id,
        office_id: &info.office_id,
        account: ACCOUNT_BINDING_AGENT,
    };
    let wrapped = wrap_code_host_credential(&key, &binding, token.as_bytes()).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not encrypt office GitHub agent credential",
        )
    })?;

    let envelope = StoredAgentAccount {
        version: VAULT_RECORD_VERSION,
        organization_id: info.org_id.clone(),
        office_id: info.office_id.clone(),
        login: login.to_owned(),
        github_user_id,
        connected_at: connected_at.to_owned(),
        wrapped_token_b64: BASE64.encode(&wrapped),
    };
    let mut bytes = serde_json::to_vec_pretty(&envelope).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not encode office GitHub agent credential envelope",
        )
    })?;
    bytes.push(b'\n');

    let github_dir = ensure_owner_only_vault_dir(office)?;
    // `write_regular_beneath` already full_syncs both the staged file and its parent directory.
    org_platform::fs::write_regular_beneath(&github_dir, Path::new(AGENT_FILE_NAME), &bytes)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not persist encrypted office GitHub agent credential",
            )
        })?;
    Ok(())
}

/// Reads non-secret agent account metadata without decrypting the token.
pub(crate) fn load_agent_metadata(
    office: &Office,
) -> Result<Option<AgentAccountMetadata>, ApiError> {
    let Some(record) = read_verified_envelope(office)? else {
        return Ok(None);
    };
    Ok(Some(AgentAccountMetadata {
        login: record.login,
        github_user_id: record.github_user_id,
        connected_at: record.connected_at,
    }))
}

/// Unwraps the stored GitHub agent token from `<office.folder()>/github/agent.json`.
pub(crate) fn load_agent_token(office: &Office) -> Result<Option<Zeroizing<String>>, ApiError> {
    let Some(record) = read_verified_envelope(office)? else {
        return Ok(None);
    };
    let key = derive_code_host_wrapping_key(office)?;
    let ciphertext = BASE64.decode(&record.wrapped_token_b64).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential ciphertext is malformed",
        )
    })?;
    let info = office.info();
    let binding = CodeHostCredentialBinding {
        organization_id: &info.org_id,
        office_id: &info.office_id,
        account: ACCOUNT_BINDING_AGENT,
    };
    let plaintext = unwrap_code_host_credential(&key, &binding, &ciphertext).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential failed decryption or binding verification",
        )
    })?;
    let raw = std::str::from_utf8(&plaintext).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "office GitHub agent credential payload is not valid UTF-8",
        )
    })?;
    let token = validate_token(raw)?;
    Ok(Some(token))
}

/// Durably removes `<office.folder()>/github/agent.json` if present (idempotent if absent).
pub(crate) fn delete_agent_token(office: &Office) -> Result<(), ApiError> {
    let github_dir = agent_vault_dir(office);
    match fs::symlink_metadata(&github_dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "office github directory must be a real directory (never a symlink)",
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::StorageError,
                "could not inspect office github directory",
            ));
        }
    }
    let uid = effective_uid_or_err()?;
    org_platform::fs::verify_owner_only_ancestors(&github_dir, office.folder(), uid).map_err(
        |_| {
            ApiError::new(
                ErrorCode::StorageError,
                "office github directory hierarchy failed owner-only verification",
            )
        },
    )?;
    let canonical_office = fs::canonicalize(office.folder()).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageError,
            "could not resolve office directory",
        )
    })?;
    let rel_record = Path::new(GITHUB_DIR_NAME).join(AGENT_FILE_NAME);
    let removed = org_platform::fs::remove_regular_beneath(&canonical_office, &rel_record)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not remove office GitHub agent credential",
            )
        })?;
    if removed {
        let dir =
            org_platform::fs::open_directory_beneath(&canonical_office, Path::new(GITHUB_DIR_NAME))
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::StorageError,
                        "could not open office github directory for sync",
                    )
                })?;
        org_platform::fs::full_sync(&dir).map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not flush GitHub credential vault to disk",
            )
        })?;
    }
    Ok(())
}
