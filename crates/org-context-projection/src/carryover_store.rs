//! The pending conversation carry-over of one agent (`TASK-391`): `carryover.v1.json` (0600,
//! atomic, written only when an import commits) and the staged import parts, `carryover.part`
//! (0600), in the agent's session folder, which the sandbox denies to managed agents. The next
//! start opens a fresh session with it and deletes it after the final part succeeds.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use org_agent_runtime::carryover::{
    ContextProjectionPacket, ProjectionMode, CONTEXT_PROJECTION_PACKET_VERSION,
};
use org_proto::conversation::MAX_CARRYOVER_BYTES;
use serde::{Deserialize, Serialize};

use super::airlock::{
    map_storage_error, merge_projection_delta as validate_projection_delta,
    AirlockDeltaMergeRequest, AirlockProjectionError, ValidatedAirlockDelta,
};
use super::export::sha256_hex;
use org_office::private_fs::{private_dir, private_dir_synced, sync_dir, write_private_atomic};

/// Largest record read: the document (sanitized, so at most twice its size escaped) and a few
/// short fields.
/// A staged import untouched this long was abandoned.
const STAGED_PART_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const MAX_RECORD_BYTES: u64 = 2 * MAX_CARRYOVER_BYTES as u64 + 64 * 1024;

/// A canonical signed [`ContextProjectionPacket`] v1 and the office-verified provenance of who
/// staged it (`ADR-0048`, `TASK-433.2`; replaces `CarryoverRecord` in place).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionRecord {
    pub employee_id: String,
    pub imported_by_name: String,
    pub imported_by_handle: Option<String>,
    pub imported_by_relation: String,
    pub imported_at: String,
    pub packet: ContextProjectionPacket,
}

/// On-disk record with its committed import generation identity.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProjection {
    record: ContextProjectionRecord,
    generation: String,
}

impl StoredProjection {
    fn delivery_id(&self) -> String {
        self.generation.clone()
    }
}

/// How much of a carry-over its parts already delivered (`TASK-391.1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CarryoverProgress {
    /// Parts completed by a runtime.
    pub parts: u32,
    /// Document bytes those parts covered.
    pub bytes: u64,
}

/// Per-generation progress checkpoint keyed by the committed import identity.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgressRecord {
    digest: String,
    parts: u32,
    bytes: u64,
}

/// What this office process knows was delivered, per agent: the record's digest and how far.
type DeliveredCarryovers = std::collections::HashMap<(String, String), Delivered>;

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

    fn generation_progress_path(&self, employee_id: &str, digest: &str) -> io::Result<PathBuf> {
        self.employee_file(
            employee_id,
            &format!(
                "carryover-progress.{}.v1.json",
                sha256_hex(digest.as_bytes())
            ),
        )
    }

    // Only prune after identifying the current committed import, under the delivery lock.
    fn prune_generation_progress(&self, employee_id: &str, keep: Option<&str>) {
        let Ok(dir) = self.employee_dir(employee_id) else {
            return;
        };
        let keep = keep.and_then(|digest| self.generation_progress_path(employee_id, digest).ok());
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name
                .strip_prefix("carryover-progress.")
                .and_then(|name| name.strip_suffix(".v1.json"))
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                && keep.as_ref() != Some(&entry.path())
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Whether `employee_id` has an undelivered carry-over waiting (a cheap `lstat`).
    pub fn has_carryover(&self, employee_id: &str) -> bool {
        let delivered = self.delivered();
        if delivered.iter().any(|((employee, _), state)| {
            employee == employee_id && matches!(state, Delivered::All)
        }) {
            if let Ok(Some(record)) = self.read_stored(employee_id) {
                return !matches!(
                    delivered.get(&(employee_id.to_owned(), record.delivery_id())),
                    Some(Delivered::All)
                );
            }
        }
        self.carryover_path(employee_id)
            .is_ok_and(|path| fs::symlink_metadata(path).is_ok())
    }

    /// Atomically replaces `record.employee_id`'s pending projection, with nothing delivered.
    pub fn write_carryover(&self, record: &ContextProjectionRecord) -> io::Result<()> {
        record
            .packet
            .validate(&sha256_hex)
            .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
        let mut delivered = self.delivered();
        let dir = self.employee_dir(&record.employee_id)?;
        ensure_owner_dirs_synced(&self.sessions_root, &dir)?;
        let mut nonce = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| io::Error::other("cannot generate carry-over identity"))?;
        let stored = StoredProjection {
            record: record.clone(),
            generation: format!("import:{}", sha256_hex(&nonce)),
        };
        write_atomic_json(&self.carryover_path(&record.employee_id)?, &stored)?;
        delivered.retain(|(employee, _), _| employee != &record.employee_id);
        self.prune_generation_progress(&record.employee_id, None);
        Ok(())
    }

    /// Atomically validates `req` (schema version, canonical SHA-256 digest, expected digest,
    /// provenance consistency, and byte bounds) and stages the redacted Airlock delta into
    /// `carryover.v1.json` under the delivery lock (`ADR-0048`, `TASK-433.3` AC #3).
    ///
    /// If any validation check or combined `MAX_CARRYOVER_BYTES` bound fails, neither the
    /// on-disk `carryover.v1.json` nor the in-memory delivery table is modified.
    pub fn merge_projection_delta(
        &self,
        req: &AirlockDeltaMergeRequest,
        active_secrets: &[&str],
        imported_at: &str,
    ) -> Result<ValidatedAirlockDelta, AirlockProjectionError> {
        let mut delivered = self.delivered();
        let validated = validate_projection_delta(req, active_secrets)?;
        let emp_id = validated.employee_id.as_str();
        let existing = match self.read_stored(emp_id) {
            Ok(Some(stored))
                if !matches!(
                    delivered.get(&(emp_id.to_owned(), stored.delivery_id())),
                    Some(Delivered::All)
                ) =>
            {
                Some(stored.record)
            }
            Ok(_) => None,
            Err(err) => return Err(map_storage_error(err)),
        };

        let mut merged_record = match existing {
            Some(mut record) => {
                record.packet.delta = Some(validated.delta.clone());
                record.packet.seal(&sha256_hex);
                record
            }
            None => {
                let mut packet = ContextProjectionPacket {
                    version: CONTEXT_PROJECTION_PACKET_VERSION,
                    source_runtime: req.packet.source_runtime.clone(),
                    source_session_id: req.packet.source_session_id.clone(),
                    projection_mode: req.packet.projection_mode,
                    objective: String::new(),
                    compaction_summary: None,
                    turns: Vec::new(),
                    dropped_turns: 0,
                    delta: Some(validated.delta.clone()),
                    digest_sha256: String::new(),
                };
                packet.seal(&sha256_hex);
                ContextProjectionRecord {
                    employee_id: emp_id.to_owned(),
                    imported_by_name: "Office Airlock".to_owned(),
                    imported_by_handle: None,
                    imported_by_relation: "office_supervisor".to_owned(),
                    imported_at: imported_at.to_owned(),
                    packet,
                }
            }
        };

        let rendered_bytes = merged_record.packet.render_document().len();
        if rendered_bytes > MAX_CARRYOVER_BYTES {
            return Err(AirlockProjectionError::ByteBoundExceeded(format!(
                "merged projection document ({rendered_bytes} bytes) exceeds MAX_CARRYOVER_BYTES ({MAX_CARRYOVER_BYTES})"
            )));
        }
        merged_record
            .packet
            .validate(&sha256_hex)
            .map_err(|msg| AirlockProjectionError::DigestMismatch(msg.to_owned()))?;
        let dir = self.employee_dir(emp_id).map_err(map_storage_error)?;
        ensure_owner_dirs_synced(&self.sessions_root, &dir).map_err(map_storage_error)?;
        let mut nonce = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).map_err(
            |_| AirlockProjectionError::Storage("cannot generate delta identity".into()),
        )?;
        let stored = StoredProjection {
            record: {
                merged_record.imported_at = imported_at.to_owned();
                merged_record
            },
            generation: format!("airlock-delta:{}", sha256_hex(&nonce)),
        };
        let path = self.carryover_path(emp_id).map_err(map_storage_error)?;
        write_atomic_json(&path, &stored).map_err(map_storage_error)?;
        delivered.retain(|(employee, _), _| employee != emp_id);
        self.prune_generation_progress(emp_id, None);
        Ok(validated)
    }

    /// `employee_id`'s undelivered projection, its generation identity and how much of it was
    /// already delivered. A record fully delivered whose delete failed is deleted now and never
    /// returned again.
    pub fn pending_carryover(
        &self,
        employee_id: &str,
    ) -> io::Result<Option<(ContextProjectionRecord, String, CarryoverProgress)>> {
        let mut delivered = self.delivered();
        self.discard_abandoned_carryover_part(employee_id);
        let Some(stored) = self.read_stored(employee_id)? else {
            return Ok(None);
        };
        let digest = stored.delivery_id();
        self.prune_generation_progress(employee_id, Some(&digest));
        let record = stored.record;
        let key = (employee_id.to_owned(), digest.clone());
        delivered
            .retain(|(employee, generation), _| employee != employee_id || generation == &digest);
        let progress = match delivered.get(&key) {
            Some(Delivered::All) => {
                if self.remove_carryover(employee_id).is_ok() {
                    delivered.remove(&key);
                }
                return Ok(None);
            }
            Some(Delivered::Upto(progress)) => {
                self.save_progress(employee_id, &digest, *progress);
                *progress
            }
            _ => self.read_progress(employee_id, &digest),
        };
        let rendered_len = record.packet.render_document().len() as u64;
        if record.packet.is_empty() || rendered_len == 0 || progress.bytes == rendered_len {
            if self.remove_carryover(employee_id).is_ok() {
                delivered.remove(&key);
            } else {
                delivered.insert(key, Delivered::All);
            }
            return Ok(None);
        }
        Ok(Some((record, digest, progress)))
    }

    /// Returns `true` when an undelivered explicit manual import is pending (so automatic
    /// failover projection never overwrites an operator-staged import).
    pub fn has_pending_manual_import(&self, employee_id: &str) -> bool {
        self.read_stored(employee_id)
            .ok()
            .flatten()
            .is_some_and(|s| s.record.packet.projection_mode == ProjectionMode::ManualImport)
    }

    /// Removes any pending automatic (non-manual) projection for `employee_id`, leaving an
    /// explicit `ManualImport` untouched (used on explicit `fresh = true` starts).
    pub fn clear_auto_projection(&self, employee_id: &str) {
        let mut delivered = self.delivered();
        if let Ok(Some(stored)) = self.read_stored(employee_id) {
            if stored.record.packet.projection_mode != ProjectionMode::ManualImport {
                let digest = stored.delivery_id();
                if self.remove_carryover(employee_id).is_ok() {
                    delivered.remove(&(employee_id.to_owned(), digest));
                } else {
                    delivered.insert((employee_id.to_owned(), digest), Delivered::All);
                }
            }
        }
    }

    /// Records that `progress` of the carry-over identified by `digest` is delivered, so a later
    /// start resumes after it (`TASK-391.1`). Kept in memory as well, so a failed write never
    /// repeats a part while the office runs.
    pub fn advance_carryover(&self, employee_id: &str, digest: &str, progress: CarryoverProgress) {
        let mut delivered = self.delivered();
        match self.read_stored(employee_id) {
            Ok(Some(current)) if current.delivery_id() == digest => {}
            Ok(_) => return,
            Err(_) => {}
        }
        let key = (employee_id.to_owned(), digest.to_owned());
        if matches!(delivered.get(&key), Some(Delivered::All)) {
            return;
        }
        delivered.insert(key, Delivered::Upto(progress));
        self.save_progress(employee_id, digest, progress);
    }

    fn save_progress(&self, employee_id: &str, digest: &str, progress: CarryoverProgress) {
        let saved = ProgressRecord {
            digest: digest.to_owned(),
            parts: progress.parts,
            bytes: progress.bytes,
        };
        if let Ok(path) = self.generation_progress_path(employee_id, digest) {
            let _ = write_atomic_json(&path, &saved);
        }
    }

    /// Deletes `employee_id`'s carry-over once its last part is delivered, only if it is still
    /// the committed import identified by `digest`, so an import committed since the start read
    /// it is kept. A failed delete is remembered so the record is not delivered twice.
    pub fn clear_delivered_carryover(&self, employee_id: &str, digest: &str) {
        let mut delivered = self.delivered();
        let key = (employee_id.to_owned(), digest.to_owned());
        let current = self
            .read_stored(employee_id)
            .map(|r| r.map(|r| r.delivery_id()));
        match current {
            Ok(None) => {}
            Ok(Some(current)) if current != digest => {}
            Ok(Some(_)) if self.remove_carryover(employee_id).is_ok() => {
                delivered.remove(&key);
            }
            _ => {
                delivered.insert(key, Delivered::All);
            }
        }
    }

    fn read_progress(&self, employee_id: &str, digest: &str) -> CarryoverProgress {
        let saved = self
            .generation_progress_path(employee_id, digest)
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

    /// Reads `employee_id`'s pending projection, refusing a link, a non-file, an oversized file,
    /// unknown fields, a bad version/digest, and a record naming another agent.
    pub fn read_carryover(&self, employee_id: &str) -> io::Result<Option<ContextProjectionRecord>> {
        Ok(self.read_stored(employee_id)?.map(|stored| stored.record))
    }

    fn read_stored(&self, employee_id: &str) -> io::Result<Option<StoredProjection>> {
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
        let stored: StoredProjection = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if stored.record.employee_id != employee_id
            || stored.generation.trim().is_empty()
            || stored.record.packet.validate(&sha256_hex).is_err()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "context projection file is not this agent's or failed version/digest validation",
            ));
        }
        Ok(Some(stored))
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
                self.prune_generation_progress(employee_id, None);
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

    fn test_record(doc: &str) -> ContextProjectionRecord {
        ContextProjectionRecord {
            employee_id: "emp-1".into(),
            imported_by_name: "Owner".into(),
            imported_by_handle: None,
            imported_by_relation: "owner".into(),
            imported_at: "2026-12-03T00:00:00Z".into(),
            packet: ContextProjectionPacket::from_manual_document(doc.into(), &sha256_hex),
        }
    }

    #[test]
    fn unreadable_replacement_survives_old_delivery() {
        let root = tempfile::tempdir().unwrap();
        let store = CarryoverStore::new(root.path().join("sessions"));
        let record = test_record("replacement");
        store.write_carryover(&record).unwrap();
        let (_, generation, _) = store.pending_carryover("emp-1").unwrap().unwrap();
        let path = store.carryover_path("emp-1").unwrap();
        let progress = store
            .generation_progress_path("emp-1", &generation)
            .unwrap();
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
    fn missing_generation_unknown_fields_bad_version_or_tampered_digest_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let store = CarryoverStore::new(root.path().join("sessions"));
        let record = test_record("body");
        store.write_carryover(&record).unwrap();
        let path = store.carryover_path("emp-1").unwrap();

        let without_generation = serde_json::json!({ "record": record });
        fs::write(&path, serde_json::to_vec(&without_generation).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());
        assert!(store.pending_carryover("emp-1").is_err());

        let empty_generation = serde_json::json!({ "record": record, "generation": "   " });
        fs::write(&path, serde_json::to_vec(&empty_generation).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());

        let unknown_field = serde_json::json!({
            "record": record,
            "generation": "import:abc",
            "legacy_extra": true,
        });
        fs::write(&path, serde_json::to_vec(&unknown_field).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());

        let mut bad_version = record.clone();
        bad_version.packet.version = 2;
        bad_version.packet.seal(&sha256_hex);
        let bad_version_stored = serde_json::json!({
            "record": bad_version,
            "generation": "import:abc",
        });
        fs::write(&path, serde_json::to_vec(&bad_version_stored).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());

        let mut tampered = record;
        tampered.packet.turns[0].text = "tampered".into();
        let tampered_stored = serde_json::json!({
            "record": tampered,
            "generation": "import:abc",
        });
        fs::write(&path, serde_json::to_vec(&tampered_stored).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());
    }

    #[test]
    fn unreadable_import_retains_its_ack_without_overwriting_another_generation() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let store = CarryoverStore::new(sessions.clone());
        let record = test_record("some text");
        store.write_carryover(&record).unwrap();
        let (_, old, _) = store.pending_carryover("emp-1").unwrap().unwrap();
        store.write_carryover(&record).unwrap();
        let (_, current, _) = store.pending_carryover("emp-1").unwrap().unwrap();
        let path = store.carryover_path("emp-1").unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"invalid json").unwrap();
        let progress = CarryoverProgress { parts: 1, bytes: 4 };
        store.advance_carryover("emp-1", &current, progress);
        store.advance_carryover("emp-1", &old, CarryoverProgress { parts: 2, bytes: 8 });
        store.clear_delivered_carryover("emp-1", &old);
        assert!(store
            .generation_progress_path("emp-1", &current)
            .unwrap()
            .exists());
        fs::write(&path, bytes).unwrap();
        let expected = Some((record, current, progress));
        drop(store);
        let reopened = CarryoverStore::new(sessions);
        assert_eq!(reopened.pending_carryover("emp-1").unwrap(), expected);
        assert!(!reopened
            .generation_progress_path("emp-1", &old)
            .unwrap()
            .exists());
    }

    #[test]
    fn identical_document_replacement_has_independent_generation() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let store = CarryoverStore::new(sessions.clone());
        let mut record = test_record("same text");
        store.write_carryover(&record).unwrap();
        let (_, old, _) = store.pending_carryover("emp-1").unwrap().unwrap();
        record.imported_by_name = "Another sender".into();
        store.write_carryover(&record).unwrap();
        let (_, new, _) = store.pending_carryover("emp-1").unwrap().unwrap();
        assert_ne!(old, new);
        let progress = CarryoverProgress { parts: 1, bytes: 4 };
        store.advance_carryover("emp-1", &old, progress);
        store.clear_delivered_carryover("emp-1", &old);
        assert_eq!(
            CarryoverStore::new(sessions.clone())
                .pending_carryover("emp-1")
                .unwrap(),
            Some((record.clone(), new.clone(), CarryoverProgress::default()))
        );
        store.advance_carryover("emp-1", &new, progress);
        store.advance_carryover("emp-1", &old, CarryoverProgress { parts: 2, bytes: 8 });
        assert_eq!(
            CarryoverStore::new(sessions)
                .pending_carryover("emp-1")
                .unwrap(),
            Some((record.clone(), new.clone(), progress))
        );
        // Even a byte-for-byte duplicate import starts a new generation.
        store.write_carryover(&record).unwrap();
        let (_, duplicate, progress) = store.pending_carryover("emp-1").unwrap().unwrap();
        assert_ne!(new, duplicate);
        assert_eq!(progress, CarryoverProgress::default());
        store.clear_delivered_carryover("emp-1", &new);
        assert!(store.has_carryover("emp-1"));
        store.clear_delivered_carryover("emp-1", &duplicate);
        assert!(!store.has_carryover("emp-1"));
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

    #[test]
    fn store_rejects_legacy_carryover_record_and_distinguishes_manual_from_auto_projection() {
        let root = tempfile::tempdir().unwrap();
        let store = CarryoverStore::new(root.path().join("sessions"));
        let path = store.carryover_path("emp-1").unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Legacy flat CarryoverRecord JSON must fail closed (Rule #7: no legacy shims).
        let legacy = serde_json::json!({
            "version": 1,
            "employee_id": "emp-1",
            "imported_by_name": "Owner",
            "imported_by_handle": null,
            "imported_by_relation": "owner",
            "imported_at": "2026-12-03T00:00:00Z",
            "document": "legacy text",
            "generation": "import:old",
        });
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(store.read_carryover("emp-1").is_err());

        // Automatic projection packet is NOT a manual import.
        let mut auto_packet =
            ContextProjectionPacket::from_manual_document("auto body".into(), &sha256_hex);
        auto_packet.projection_mode = ProjectionMode::CrossHarnessSwitch;
        auto_packet.seal(&sha256_hex);
        let auto_rec = ContextProjectionRecord {
            employee_id: "emp-1".into(),
            imported_by_name: "Office Supervisor".into(),
            imported_by_handle: None,
            imported_by_relation: "office_supervisor".into(),
            imported_at: "2026-12-04T00:00:00Z".into(),
            packet: auto_packet,
        };
        store.write_carryover(&auto_rec).unwrap();
        assert!(store.has_carryover("emp-1"));
        assert!(!store.has_pending_manual_import("emp-1"));

        // Explicit manual import IS recognized so auto-projection never overwrites it.
        let manual = test_record("manual body");
        store.write_carryover(&manual).unwrap();
        assert!(store.has_pending_manual_import("emp-1"));
    }
}
