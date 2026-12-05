//! Pending-start and active-turn records, history, and startup recovery scanning
//! (`LIVE-9..13`, `ADR-0030`).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;

use crate::redact::redact_json;

use super::{
    ensure_owner_dirs, is_safe_id, read_optional_json, rfc3339_now, write_atomic_json,
    ActiveTurnRecord, PendingStartRecord, ProcessExitOracle, RecoveryAction, RecoveryReport,
    SessionStore, MAX_RESUME_ATTEMPTS,
};

const PENDING_NOT_PROVEN_EXITED: &str = "prior pending-start process could not be proven exited";
const ACTIVE_NOT_PROVEN_EXITED: &str =
    "prior active-turn process is still running or could not be verified exited";

impl SessionStore {
    pub fn write_pending_start(&self, record: &PendingStartRecord) -> io::Result<()> {
        let dir = self.employee_dir(&record.employee_id)?;
        ensure_owner_dirs(&dir)?;
        write_atomic_json(&self.pending_start_path(&record.employee_id)?, record)
    }

    pub fn clear_pending_start(&self, employee_id: &str) -> io::Result<()> {
        let path = self.pending_start_path(employee_id)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn read_pending_start(&self, employee_id: &str) -> io::Result<Option<PendingStartRecord>> {
        read_optional_json(&self.pending_start_path(employee_id)?)
    }

    pub fn write_active_turn(&self, record: &ActiveTurnRecord) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let dir = self.employee_dir(&record.employee_id)?;
        ensure_owner_dirs(&dir)?;
        write_atomic_json(&self.active_turn_path(&record.employee_id)?, record)
    }

    /// Atomically reads, mutates, and rewrites `active-turn.v1.json` under the store lock so
    /// concurrent socket/RPC/pump updates cannot clobber one another.
    pub fn update_active_turn(
        &self,
        employee_id: &str,
        mutate: impl FnOnce(&mut ActiveTurnRecord),
    ) -> io::Result<bool> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.active_turn_path(employee_id)?;
        let Some(mut record) = read_optional_json::<ActiveTurnRecord>(&path)? else {
            return Ok(false);
        };
        mutate(&mut record);
        write_atomic_json(&path, &record)?;
        Ok(true)
    }

    /// Atomically upserts `active-turn.v1.json` with `active = false` and `recovery_required = true`
    /// under the store lock so an unverified teardown cannot disappear across restarts even when
    /// no active-turn record was previously written (`AE-07`, `TASK-166`).
    pub fn persist_recovery_required(
        &self,
        employee_id: &str,
        run_id: Option<&str>,
        session_id: Option<&str>,
        runtime_session_id: Option<&str>,
    ) -> io::Result<()> {
        self.persist_recovery_required_with_reason(
            employee_id,
            run_id,
            session_id,
            runtime_session_id,
            None,
        )
        .map(|_| ())
    }

    /// Like [`Self::persist_recovery_required`], optionally populating `recovery_reason` when
    /// absent and returning `Ok(true)` iff `recovery_required` freshly transitioned `false -> true`.
    pub(crate) fn persist_recovery_required_with_reason(
        &self,
        employee_id: &str,
        run_id: Option<&str>,
        session_id: Option<&str>,
        runtime_session_id: Option<&str>,
        reason: Option<&str>,
    ) -> io::Result<bool> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let dir = self.employee_dir(employee_id)?;
        ensure_owner_dirs(&dir)?;
        let path = self.active_turn_path(employee_id)?;
        let (freshly_entered, record) = match read_optional_json::<ActiveTurnRecord>(&path)? {
            Some(mut rec) => {
                let fresh = !rec.recovery_required;
                rec.active = false;
                rec.recovery_required = true;
                if rec.recovery_reason.is_none() {
                    rec.recovery_reason = reason.map(str::to_owned);
                }
                rec.updated_at = rfc3339_now();
                (fresh, rec)
            }
            None => (
                true,
                ActiveTurnRecord {
                    version: 1,
                    employee_id: employee_id.to_owned(),
                    run_id: run_id.unwrap_or_default().to_owned(),
                    session_id: session_id.unwrap_or_default().to_owned(),
                    runtime_session_id: runtime_session_id.map(str::to_owned),
                    mark: String::new(),
                    pid: None,
                    pgid: None,
                    started_identity: None,
                    boot_identity: None,
                    objective: String::new(),
                    attachment_ids: Vec::new(),
                    accepted_commands: Vec::new(),
                    resume_attempts: 0,
                    consecutive_stalls: 0,
                    stall_locked: false,
                    recovery_required: true,
                    wakes: Vec::new(),
                    recovery_reason: reason.map(str::to_owned),
                    active: false,
                    updated_at: rfc3339_now(),
                },
            ),
        };
        write_atomic_json(&path, &record)?;
        Ok(freshly_entered)
    }

    pub fn read_active_turn(&self, employee_id: &str) -> io::Result<Option<ActiveTurnRecord>> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        read_optional_json(&self.active_turn_path(employee_id)?)
    }

    /// Lists all persisted `active-turn.v1.json` records currently flagged `recovery_required`.
    pub fn list_recovery_required_turns(&self) -> io::Result<Vec<ActiveTurnRecord>> {
        if !self.sessions_root.exists() {
            return Ok(Vec::new());
        }
        let mut dirs: Vec<String> = fs::read_dir(&self.sessions_root)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .filter(|name| is_safe_id(name))
            .collect();
        dirs.sort();
        let mut out = Vec::new();
        for employee_id in dirs {
            if let Ok(Some(rec)) = self.read_active_turn(&employee_id) {
                if rec.recovery_required {
                    out.push(rec);
                }
            }
        }
        Ok(out)
    }

    /// Appends one redacted JSON line to `history.jsonl` with mode `0600` (`ENROLL-3`).
    pub fn append_history(
        &self,
        employee_id: &str,
        entry: &serde_json::Value,
        active_secrets: &[&str],
    ) -> io::Result<()> {
        let dir = self.employee_dir(employee_id)?;
        ensure_owner_dirs(&dir)?;
        // Redact structurally, then serialize: every string (and every value under a secret
        // key) goes through the choke-point and the line always stays valid JSON.
        let redacted =
            serde_json::to_string(&redact_json(entry, active_secrets)).map_err(io::Error::other)?;
        let path = self.history_path(employee_id)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)?;
        writeln!(file, "{redacted}")?;
        file.flush()
    }

    /// Scans all employee session folders on startup and decides per-employee recovery actions
    /// (`ADR-0030`, `LIVE-9..11`). Fails closed into `RecoveryRequired` whenever prior process exit
    /// cannot be proven or resume attempts reach [`MAX_RESUME_ATTEMPTS`].
    pub fn recover_on_startup(&self, oracle: &dyn ProcessExitOracle) -> io::Result<RecoveryReport> {
        let mut report = RecoveryReport::default();
        if !self.sessions_root.exists() {
            return Ok(report);
        }
        let mut dirs: Vec<String> = fs::read_dir(&self.sessions_root)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .filter(|name| is_safe_id(name))
            .collect();
        dirs.sort();
        for employee_id in dirs {
            let action = self.recover_employee_with(
                &employee_id,
                oracle,
                &mut report.exited,
                Some(&mut report.newly_recovery_required),
            )?;
            if action != RecoveryAction::Clean {
                report.actions.push(action);
            }
        }
        Ok(report)
    }

    pub(crate) fn recover_employee(
        &self,
        employee_id: &str,
        oracle: &dyn ProcessExitOracle,
        exited: &mut Vec<String>,
    ) -> io::Result<RecoveryAction> {
        self.recover_employee_with(employee_id, oracle, exited, None)
    }

    fn recover_employee_with(
        &self,
        employee_id: &str,
        oracle: &dyn ProcessExitOracle,
        exited: &mut Vec<String>,
        newly_recovery: Option<&mut Vec<(String, String)>>,
    ) -> io::Result<RecoveryAction> {
        let pending = self.read_pending_start(employee_id)?;
        let active = self.read_active_turn(employee_id)?;

        if let Some(pending) = pending {
            let gone = oracle
                .prove_exited(&pending.mark, None, None, None)
                .unwrap_or(false);
            if !gone {
                return self.mark_recovery_required(
                    employee_id,
                    active,
                    Some(&pending),
                    PENDING_NOT_PROVEN_EXITED,
                    newly_recovery,
                );
            }
            self.clear_pending_start(employee_id)?;
            if active.is_none() {
                // Gone before any turn was recorded: its turn permit may be released.
                exited.push(employee_id.to_owned());
            }
        }

        let Some(mut turn) = active else {
            return Ok(RecoveryAction::Clean);
        };
        let gone = oracle
            .prove_exited(
                &turn.mark,
                turn.pid,
                turn.started_identity.as_deref(),
                turn.boot_identity.as_deref(),
            )
            .unwrap_or(false);
        if gone {
            // Also lets a turn permit the dead office held be released (`TASK-333.21`).
            exited.push(employee_id.to_owned());
        }
        // Wakes are cleared only when a turn completes: a drained turn that still holds
        // them was interrupted, so it resumes and its wakes are re-queued. An idle record
        // still probes exit first so a prior-generation permit is either released cleanly or
        // held with a recorded recovery reason (`TASK-333.27`).
        if !turn.active && turn.wakes.is_empty() && !turn.recovery_required && !turn.stall_locked {
            if !gone {
                return self.mark_recovery_required(
                    employee_id,
                    Some(turn),
                    None,
                    ACTIVE_NOT_PROVEN_EXITED,
                    newly_recovery,
                );
            }
            return Ok(RecoveryAction::Clean);
        }
        if turn.stall_locked {
            return Ok(RecoveryAction::RecoveryRequired {
                employee_id: employee_id.to_owned(),
                reason: "session requires stall clearance".to_owned(),
            });
        }
        // An unproven exit is re-checked on every restart; other reasons stay until cleared.
        if gone
            && matches!(
                turn.recovery_reason.as_deref(),
                Some(PENDING_NOT_PROVEN_EXITED | ACTIVE_NOT_PROVEN_EXITED)
            )
        {
            turn.recovery_reason = None;
        }
        if let Some(reason) = turn.recovery_reason {
            return Ok(RecoveryAction::RecoveryRequired {
                employee_id: employee_id.to_owned(),
                reason,
            });
        }
        if !gone {
            return self.mark_recovery_required(
                employee_id,
                Some(turn),
                None,
                ACTIVE_NOT_PROVEN_EXITED,
                newly_recovery,
            );
        }
        if turn.resume_attempts >= MAX_RESUME_ATTEMPTS {
            return self.mark_recovery_required(
                employee_id,
                Some(turn),
                None,
                "maximum automatic restart resume attempts (3) exhausted",
                newly_recovery,
            );
        }
        turn.resume_attempts += 1;
        let attempt = turn.resume_attempts;
        self.write_active_turn(&turn)?;
        Ok(RecoveryAction::Resume {
            employee_id: employee_id.to_owned(),
            runtime_session_id: turn.runtime_session_id,
            previous_objective: turn.objective,
            accepted_commands: turn.accepted_commands,
            attempt,
        })
    }

    pub(super) fn mark_recovery_required(
        &self,
        employee_id: &str,
        existing: Option<ActiveTurnRecord>,
        pending: Option<&PendingStartRecord>,
        reason: &str,
        newly_recovery: Option<&mut Vec<(String, String)>>,
    ) -> io::Result<RecoveryAction> {
        let freshly_entered = {
            let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            let dir = self.employee_dir(employee_id)?;
            ensure_owner_dirs(&dir)?;
            let path = self.active_turn_path(employee_id)?;
            let on_disk = read_optional_json::<ActiveTurnRecord>(&path)?;
            let was_recovery = on_disk
                .as_ref()
                .or(existing.as_ref())
                .is_some_and(|t| t.recovery_required);
            let record = match on_disk.or(existing) {
                Some(mut turn) => {
                    turn.active = false;
                    turn.recovery_required = true;
                    turn.recovery_reason = Some(reason.to_owned());
                    turn.updated_at = rfc3339_now();
                    turn
                }
                None => ActiveTurnRecord {
                    version: 1,
                    employee_id: employee_id.to_owned(),
                    run_id: pending.map_or_else(String::new, |p| p.run_id.clone()),
                    session_id: pending.map_or_else(String::new, |p| p.session_id.clone()),
                    runtime_session_id: None,
                    mark: pending.map_or_else(String::new, |p| p.mark.clone()),
                    pid: None,
                    pgid: None,
                    started_identity: None,
                    boot_identity: None,
                    objective: String::new(),
                    attachment_ids: Vec::new(),
                    accepted_commands: Vec::new(),
                    resume_attempts: 0,
                    consecutive_stalls: 0,
                    stall_locked: false,
                    recovery_required: true,
                    wakes: Vec::new(),
                    recovery_reason: Some(reason.to_owned()),
                    active: false,
                    updated_at: rfc3339_now(),
                },
            };
            write_atomic_json(&path, &record)?;
            !was_recovery
        };
        if freshly_entered {
            if let Some(list) = newly_recovery {
                list.push((employee_id.to_owned(), reason.to_owned()));
            }
        }
        Ok(RecoveryAction::RecoveryRequired {
            employee_id: employee_id.to_owned(),
            reason: reason.to_owned(),
        })
    }
}
