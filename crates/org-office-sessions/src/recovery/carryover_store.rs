//! The pending conversation carry-over of one agent (`TASK-391`): `carryover.v1.json` (0600,
//! atomic, written only when an import commits) and the staged import parts, `carryover.part`
//! (0600), in the agent's session folder, which the sandbox denies to managed agents. The next
//! start opens a fresh session with it and deletes it once the spawn succeeded.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use org_proto::conversation::MAX_CARRYOVER_BYTES;
use serde::{Deserialize, Serialize};

use super::{ensure_owner_dirs_synced, write_atomic_json, SessionStore};

/// Largest record read: the document (sanitized, so at most twice its size escaped) and a few
/// short fields.
/// A staged import untouched this long was abandoned.
const STAGED_PART_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const MAX_RECORD_BYTES: u64 = 2 * MAX_CARRYOVER_BYTES as u64 + 64 * 1024;

/// A redacted, sanitized document and the office-verified sender who imported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryoverRecord {
    pub version: u32,
    pub employee_id: String,
    pub imported_by_name: String,
    pub imported_by_handle: Option<String>,
    pub imported_by_relation: String,
    pub imported_at: String,
    pub document: String,
}

impl SessionStore {
    pub fn carryover_path(&self, employee_id: &str) -> io::Result<PathBuf> {
        self.employee_file(employee_id, "carryover.v1.json")
    }

    /// Whether `employee_id` has an undelivered carry-over waiting (a cheap `lstat`).
    pub fn has_carryover(&self, employee_id: &str) -> bool {
        !self.delivered().contains_key(employee_id)
            && self
                .carryover_path(employee_id)
                .is_ok_and(|path| fs::symlink_metadata(path).is_ok())
    }

    /// Atomically replaces `record.employee_id`'s pending carry-over.
    pub fn write_carryover(&self, record: &CarryoverRecord) -> io::Result<()> {
        let mut delivered = self.delivered();
        let dir = self.employee_dir(&record.employee_id)?;
        ensure_owner_dirs_synced(&self.sessions_root, &dir)?;
        write_atomic_json(&self.carryover_path(&record.employee_id)?, record)?;
        delivered.remove(&record.employee_id);
        Ok(())
    }

    /// `employee_id`'s undelivered carry-over and its document's digest. A record already
    /// delivered whose delete failed is deleted now and never returned again.
    pub fn pending_carryover(
        &self,
        employee_id: &str,
    ) -> io::Result<Option<(CarryoverRecord, String)>> {
        let mut delivered = self.delivered();
        self.discard_abandoned_carryover_part(employee_id);
        let Some(record) = self.read_carryover(employee_id)? else {
            return Ok(None);
        };
        let digest = crate::sha256_hex(record.document.as_bytes());
        if delivered.get(employee_id) != Some(&digest) {
            return Ok(Some((record, digest)));
        }
        if self.remove_carryover(employee_id).is_ok() {
            delivered.remove(employee_id);
        }
        Ok(None)
    }

    /// Deletes `employee_id`'s carry-over once delivered, only if it is still the record whose
    /// document hashes to `digest`, so an import committed since the start read it is kept. A
    /// failed delete is remembered so the record is not delivered twice (`TASK-391.1`).
    pub fn clear_delivered_carryover(&self, employee_id: &str, digest: &str) {
        let mut delivered = self.delivered();
        let current = self
            .read_carryover(employee_id)
            .map(|r| r.map(|r| crate::sha256_hex(r.document.as_bytes())));
        match current {
            Ok(None) => {}
            Ok(Some(current)) if current != digest => {}
            _ if self.remove_carryover(employee_id).is_ok() => {}
            _ => {
                delivered.insert(employee_id.to_owned(), digest.to_owned());
            }
        }
    }

    fn delivered(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, String>> {
        self.carryover_delivered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Reads `employee_id`'s pending carry-over, refusing a link, a non-file, an oversized file
    /// and a record naming another agent.
    pub fn read_carryover(&self, employee_id: &str) -> io::Result<Option<CarryoverRecord>> {
        let path = self.carryover_path(employee_id)?;
        let file = match org_platform::fs::open_nofollow_ro(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "carry-over file is too large",
            ));
        }
        let record: CarryoverRecord = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if record.version != 1 || record.employee_id != employee_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "carry-over file is not this agent's",
            ));
        }
        Ok(Some(record))
    }

    pub fn carryover_part_path(&self, employee_id: &str) -> io::Result<PathBuf> {
        self.employee_file(employee_id, "carryover.part")
    }

    /// Appends one import part at `offset` to the staged document (0600, never through a link),
    /// returning the staged size. Offset 0 starts over; any other offset must equal the staged
    /// size, so a part out of order is refused (`ErrorKind::InvalidInput`), as is a document
    /// growing past [`MAX_CARRYOVER_BYTES`].
    pub fn append_carryover_part(
        &self,
        employee_id: &str,
        offset: u64,
        part: &[u8],
    ) -> io::Result<u64> {
        let dir = self.employee_dir(employee_id)?;
        ensure_owner_dirs_synced(&self.sessions_root, &dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.carryover_part_path(employee_id)?)?;
        let staged = file.metadata()?.len();
        let total = offset.saturating_add(part.len() as u64);
        if staged != offset || total > MAX_CARRYOVER_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "part out of order or document too large",
            ));
        }
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(part)?;
        Ok(total)
    }

    /// Removes a staged import nobody finished within [`STAGED_PART_TTL`].
    fn discard_abandoned_carryover_part(&self, employee_id: &str) {
        let Ok(path) = self.carryover_part_path(employee_id) else {
            return;
        };
        let abandoned = fs::symlink_metadata(&path)
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STAGED_PART_TTL));
        if abandoned {
            let _ = fs::remove_file(path);
        }
    }

    /// Removes the staged import document, after a refused part.
    pub fn discard_carryover_part(&self, employee_id: &str) {
        if let Ok(path) = self.carryover_part_path(employee_id) {
            let _ = fs::remove_file(path);
        }
    }

    /// Reads and removes the staged import document.
    pub fn take_carryover_part(&self, employee_id: &str) -> io::Result<Vec<u8>> {
        let path = self.carryover_part_path(employee_id)?;
        let file = org_platform::fs::open_nofollow_ro(&path)?;
        let mut bytes = Vec::new();
        file.take(MAX_CARRYOVER_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        fs::remove_file(&path)?;
        Ok(bytes)
    }

    fn remove_carryover(&self, employee_id: &str) -> io::Result<()> {
        match fs::remove_file(self.carryover_path(employee_id)?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}
