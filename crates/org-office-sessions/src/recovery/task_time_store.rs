//! Durable office-local completed task working time totals (`TASK-415`).
//!
//! Stored under `<durable>/local/offices/<office_id>/sessions/task-working-time.v1.json` (mode
//! `0600`, atomic rename). Reads (`tasks.list`, `tasks.inspect`) serve from the in-memory cache
//! without blocking on disk I/O; completed turn flushes update memory first and persist the latest
//! snapshot under a separate disk lock so concurrent writers never clobber newer totals.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::{ensure_owner_dirs, read_optional_json, write_atomic_json, SessionStore};

const TASK_WORKING_TIME_VERSION: u32 = 1;
const TASK_WORKING_TIME_FILE: &str = "task-working-time.v1.json";
const MAX_TASK_KEY_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskWorkingTimeFile {
    version: u32,
    tasks: BTreeMap<String, u64>,
}

#[derive(Debug)]
struct TaskTimeState {
    tasks: HashMap<String, u64>,
    load_error: Option<String>,
}

#[derive(Debug)]
pub(super) struct TaskTimeStore {
    totals: Mutex<TaskTimeState>,
    disk_lock: Mutex<()>,
}

impl TaskTimeStore {
    pub(super) fn load(path: &Path) -> Self {
        match read_file_strict(path) {
            Ok(map) => Self {
                totals: Mutex::new(TaskTimeState {
                    tasks: map
                        .into_iter()
                        .filter(|(key, _)| valid_task_key(key))
                        .collect(),
                    load_error: None,
                }),
                disk_lock: Mutex::new(()),
            },
            Err(err) => {
                eprintln!(
                    "org-office-sessions: task working time store unreadable ({}): {err}",
                    path.display()
                );
                Self {
                    totals: Mutex::new(TaskTimeState {
                        tasks: HashMap::new(),
                        load_error: Some(err.to_string()),
                    }),
                    disk_lock: Mutex::new(()),
                }
            }
        }
    }

    pub(super) fn completed(&self, task_key: &str) -> u64 {
        self.totals
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(task_key)
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn snapshot(&self) -> HashMap<String, u64> {
        self.totals
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .clone()
    }

    pub(super) fn record(
        &self,
        sessions_root: &Path,
        path: &Path,
        task_key: &str,
        duration_ms: u64,
    ) -> io::Result<u64> {
        if !valid_task_key(task_key) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid task_key for task working time",
            ));
        }
        let updated = {
            let mut state = self.totals.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(ref msg) = state.load_error {
                return Err(io::Error::new(io::ErrorKind::InvalidData, msg.clone()));
            }
            if duration_ms == 0 {
                return Ok(state.tasks.get(task_key).copied().unwrap_or(0));
            }
            let entry = state.tasks.entry(task_key.to_owned()).or_insert(0);
            *entry = entry.saturating_add(duration_ms);
            *entry
        };
        let _disk = self.disk_lock.lock().unwrap_or_else(|p| p.into_inner());
        let ordered: BTreeMap<String, u64> = {
            let state = self.totals.lock().unwrap_or_else(|p| p.into_inner());
            state.tasks.iter().map(|(k, &v)| (k.clone(), v)).collect()
        };
        ensure_owner_dirs(sessions_root)?;
        write_atomic_json(
            path,
            &TaskWorkingTimeFile {
                version: TASK_WORKING_TIME_VERSION,
                tasks: ordered,
            },
        )?;
        Ok(updated)
    }
}

impl SessionStore {
    pub fn task_working_time_path(&self) -> PathBuf {
        self.sessions_root.join(TASK_WORKING_TIME_FILE)
    }

    /// Reads the persisted completed task working times strictly, failing closed on any
    /// version other than [`TASK_WORKING_TIME_VERSION`].
    pub fn read_task_working_times(&self) -> io::Result<BTreeMap<String, u64>> {
        read_file_strict(&self.task_working_time_path())
    }

    /// Accumulates `duration_ms` of completed run time for `task_key` in memory and on disk,
    /// returning the new completed total for `task_key`.
    pub fn record_task_working_ms(&self, task_key: &str, duration_ms: u64) -> io::Result<u64> {
        self.task_time.record(
            &self.sessions_root,
            &self.task_working_time_path(),
            task_key,
            duration_ms,
        )
    }

    /// Returns the cached completed run time for `task_key` in milliseconds (zero disk I/O).
    pub fn completed_task_working_ms(&self, task_key: &str) -> u64 {
        self.task_time.completed(task_key)
    }

    /// Returns a point-in-time copy of all cached completed task working times (zero disk I/O).
    pub fn snapshot_task_working_ms(&self) -> HashMap<String, u64> {
        self.task_time.snapshot()
    }
}

fn read_file_strict(path: &Path) -> io::Result<BTreeMap<String, u64>> {
    let Some(file) = read_optional_json::<TaskWorkingTimeFile>(path)? else {
        return Ok(BTreeMap::new());
    };
    if file.version != TASK_WORKING_TIME_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported task working time version {}", file.version),
        ));
    }
    Ok(file.tasks)
}

fn valid_task_key(task_key: &str) -> bool {
    !task_key.is_empty()
        && task_key.len() <= MAX_TASK_KEY_LEN
        && !task_key.chars().any(char::is_control)
        && task_key.trim() == task_key
}
