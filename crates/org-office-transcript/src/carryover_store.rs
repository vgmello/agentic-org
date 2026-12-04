//! The pending conversation carry-over of one agent (`TASK-391`): `carryover.v1.json` (0600,
//! atomic, written only when an import commits) and the staged import parts, `carryover.part`
//! (0600), in the agent's session folder, which the sandbox denies to managed agents. The next
//! start opens a fresh session with it and deletes it after the final part succeeds.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use org_proto::conversation::MAX_CARRYOVER_BYTES;
use serde::{Deserialize, Serialize};

use super::export::sha256_hex;
use org_office::private_fs::{private_dir, private_dir_synced, sync_dir, write_private_atomic};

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

/// How much of a carry-over its parts already delivered (`TASK-391.1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CarryoverProgress {
    /// Parts completed by a runtime.
    pub parts: u32,
    /// Document bytes those parts covered.
    pub bytes: u64,
}

/// `carryover-progress.v1.json`: the progress of the record whose document hashes to `digest`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgressRecord {
    digest: String,
    parts: u32,
    bytes: u64,
}

/// What this office process knows was delivered, per agent: the record's digest and how far.
type DeliveredCarryovers = std::collections::HashMap<String, (String, Delivered)>;

#[derive(Debug)]
enum Delivered {
    Upto(CarryoverProgress),
    /// Every part was delivered but the record could not be deleted.
    All,
}

#[derive(Debug, Clone)]
pub struct CarryoverStore {
    sessions_root: PathBuf,
    carryover_delivered: Arc<Mutex<DeliveredCarryovers>>,
}

impl CarryoverStore {
    pub fn new(sessions_root: PathBuf) -> Self {
        Self {
            sessions_root,
            carryover_delivered: Arc::default(),
        }
    }

    fn employee_dir(&self, employee_id: &str) -> io::Result<PathBuf> {
        if employee_id.is_empty()
            || employee_id.len() > 128
            || !employee_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid employee_id for carryover store",
            ));
        }
        Ok(self.sessions_root.join(employee_id))
    }

    fn employee_file(&self, employee_id: &str, name: &str) -> io::Result<PathBuf> {
        Ok(self.employee_dir(employee_id)?.join(name))
    }

    pub fn carryover_path(&self, employee_id: &str) -> io::Result<PathBuf> {
        self.employee_file(employee_id, "carryover.v1.json")
    }

    fn progress_path(&self, employee_id: &str) -> io::Result<PathBuf> {
        self.employee_file(employee_id, "carryover-progress.v1.json")
    }

    /// Whether `employee_id` has an undelivered carry-over waiting (a cheap `lstat`).
    pub fn has_carryover(&self, employee_id: &str) -> bool {
        let delivered = self.delivered();
        if let Some((digest, Delivered::All)) = delivered.get(employee_id) {
            if let Ok(Some(record)) = self.read_carryover(employee_id) {
                return sha256_hex(record.document.as_bytes()) != *digest;
            }
        }
        self.carryover_path(employee_id)
            .is_ok_and(|path| fs::symlink_metadata(path).is_ok())
    }

    /// Atomically replaces `record.employee_id`'s pending carry-over, with nothing delivered.
    pub fn write_carryover(&self, record: &CarryoverRecord) -> io::Result<()> {
        let mut delivered = self.delivered();
        let dir = self.employee_dir(&record.employee_id)?;
        ensure_owner_dirs_synced(&self.sessions_root, &dir)?;
        write_atomic_json(&self.carryover_path(&record.employee_id)?, record)?;
        delivered.remove(&record.employee_id);
        let _ = fs::remove_file(self.progress_path(&record.employee_id)?);
        Ok(())
    }

    /// `employee_id`'s undelivered carry-over, its document's digest and how much of it was
    /// already delivered. A record fully delivered whose delete failed is deleted now and never
    /// returned again.
    pub fn pending_carryover(
        &self,
        employee_id: &str,
    ) -> io::Result<Option<(CarryoverRecord, String, CarryoverProgress)>> {
        let mut delivered = self.delivered();
        self.discard_abandoned_carryover_part(employee_id);
        let Some(record) = self.read_carryover(employee_id)? else {
            return Ok(None);
        };
        let digest = sha256_hex(record.document.as_bytes());
        let progress = match delivered.get(employee_id) {
            Some((known, Delivered::All)) if *known == digest => {
                if self.remove_carryover(employee_id).is_ok() {
                    delivered.remove(employee_id);
                }
                return Ok(None);
            }
            Some((known, Delivered::Upto(progress))) if *known == digest => *progress,
            _ => self.read_progress(employee_id, &digest),
        };
        if record.document.is_empty() || progress.bytes == record.document.len() as u64 {
            if self.remove_carryover(employee_id).is_ok() {
                delivered.remove(employee_id);
            } else {
                delivered.insert(employee_id.to_owned(), (digest, Delivered::All));
            }
            return Ok(None);
        }
        Ok(Some((record, digest, progress)))
    }

    /// Records that `progress` of the carry-over hashing to `digest` is delivered, so a later
    /// start resumes after it (`TASK-391.1`). Kept in memory as well, so a failed write never
    /// repeats a part while the office runs.
    pub fn advance_carryover(&self, employee_id: &str, digest: &str, progress: CarryoverProgress) {
        let mut delivered = self.delivered();
        delivered.insert(
            employee_id.to_owned(),
            (digest.to_owned(), Delivered::Upto(progress)),
        );
        let saved = ProgressRecord {
            digest: digest.to_owned(),
            parts: progress.parts,
            bytes: progress.bytes,
        };
        if let Ok(path) = self.progress_path(employee_id) {
            let _ = write_atomic_json(&path, &saved);
        }
    }

    /// Deletes `employee_id`'s carry-over once its last part is delivered, only if it is still
    /// the record whose document hashes to `digest`, so an import committed since the start read
    /// it is kept. A failed delete is remembered so the record is not delivered twice.
    pub fn clear_delivered_carryover(&self, employee_id: &str, digest: &str) {
        let mut delivered = self.delivered();
        let current = self
            .read_carryover(employee_id)
            .map(|r| r.map(|r| sha256_hex(r.document.as_bytes())));
        match current {
            Ok(None) => {}
            Ok(Some(current)) if current != digest => {}
            Ok(Some(_)) if self.remove_carryover(employee_id).is_ok() => {
                delivered.remove(employee_id);
            }
            _ => {
                delivered.insert(employee_id.to_owned(), (digest.to_owned(), Delivered::All));
            }
        }
    }

    fn read_progress(&self, employee_id: &str, digest: &str) -> CarryoverProgress {
        let saved = self
            .progress_path(employee_id)
            .and_then(|path| org_platform::fs::open_nofollow_ro(&path))
            .ok()
            .and_then(|file| serde_json::from_reader::<_, ProgressRecord>(file.take(4096)).ok());
        match saved {
            Some(saved) if saved.digest == digest => CarryoverProgress {
                parts: saved.parts,
                bytes: saved.bytes,
            },
            _ => CarryoverProgress::default(),
        }
    }

    fn delivered(&self) -> std::sync::MutexGuard<'_, DeliveredCarryovers> {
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
            _ => {
                let _ = fs::remove_file(self.progress_path(employee_id)?);
                Ok(())
            }
        }
    }
}

fn ensure_owner_dirs_synced(root: &Path, dir: &Path) -> io::Result<()> {
    private_dir(root)?;
    if let Some(parent) = root.parent() {
        sync_dir(parent)?;
    }
    private_dir_synced(root, dir)
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write_private_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_replacement_survives_old_delivery() {
        let root = tempfile::tempdir().unwrap();
        let store = CarryoverStore::new(root.path().join("sessions"));
        let record = CarryoverRecord {
            version: 1,
            employee_id: "emp-1".into(),
            imported_by_name: "Owner".into(),
            imported_by_handle: None,
            imported_by_relation: "owner".into(),
            imported_at: "2026-12-03T00:00:00Z".into(),
            document: "replacement".into(),
        };
        store.write_carryover(&record).unwrap();
        let path = store.carryover_path("emp-1").unwrap();
        let progress = store.progress_path("emp-1").unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"invalid json").unwrap();
        fs::write(&progress, b"preserve").unwrap();
        assert!(store.read_carryover("emp-1").is_err());
        store.clear_delivered_carryover("emp-1", &sha256_hex(b"old"));
        assert_eq!(fs::read(&path).unwrap(), b"invalid json");
        assert_eq!(fs::read(&progress).unwrap(), b"preserve");
        fs::write(&path, bytes).unwrap();
        assert!(store.has_carryover("emp-1"));
        assert_eq!(store.pending_carryover("emp-1").unwrap().unwrap().0, record);
    }

    #[test]
    fn abandoned_import_is_discarded_after_ttl() {
        let root = tempfile::tempdir().unwrap();
        let store = CarryoverStore::new(root.path().join("sessions"));
        store.append_carryover_part("emp-1", 0, b"first").unwrap();
        let path = store.carryover_part_path("emp-1").unwrap();
        assert!(store.pending_carryover("emp-1").unwrap().is_none());
        assert!(path.exists());
        let past =
            std::time::SystemTime::now() - STAGED_PART_TTL - std::time::Duration::from_secs(1);
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(past))
            .unwrap();
        assert!(store.pending_carryover("emp-1").unwrap().is_none());
        assert!(!path.exists());
    }
}
