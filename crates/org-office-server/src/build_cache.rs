//! Bounded per-agent Cargo build-cache LRU sweeper and host disk-pressure alerts (`TASK-333.86`).
//!
//! Keeps `<durable>/local/offices/<office_id>/agents/<employee_id>/cache/cargo-target` within a
//! configured total byte budget using descriptor-anchored, symlink-immune [`SafeDirHandle`]
//! operations behind `org-platform::fs`:
//! 1. Sweeps any leftover `.cargo-target-evict-*` staging directories from prior interrupted runs.
//! 2. Under brief `SessionManager::try_with_build_cache_idle` exclusion (strictly idle: no active
//!    turn, permit, queued turn, pending approval, active background task, stopping/recovery state,
//!    unmanaged binding, or external lease), stages `*/incremental` subdirectories via O(1)
//!    `renameat` into a private sibling staging directory and unlinks them unlocked.
//! 3. When aggregate cache bytes still exceed the configured cap, stages and evicts the
//!    least-recently-used idle agents' `cargo-target` contents (preserving `cargo-target`'s inode
//!    and `0700` permissions for live mounts) until within budget.
//! 4. When host disk usage exceeds the configured threshold (default `85%`), emits an urgent
//!    office-originated `disk_alert` Problem notice (`SenderKind::Office`, `OFFICE_SENDER`) to the
//!    lead (which also relays cleanly from satellite worker hosts to HQ).

use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use org_office::Office;
use org_office_sessions::SessionManager;
use org_platform::fs::{effective_uid, filesystem_usage, FilesystemUsage, SafeDirHandle};
use org_proto::msg::KIND_DISK_ALERT;

use crate::chat_calls::ChatService;

/// Environment variable overriding the total agent Cargo build-cache cap in bytes (default 10 GiB).
pub const BUILD_CACHE_MAX_BYTES_ENV: &str = "AGENTIC_ORG_BUILD_CACHE_MAX_BYTES";
/// Default total byte cap across all agents' `cache/cargo-target` directories in an office (10 GiB).
pub const DEFAULT_BUILD_CACHE_MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Environment variable overriding the host disk usage alert threshold percentage (`1..=99`, default `85`).
pub const DISK_ALERT_THRESHOLD_PERCENT_ENV: &str = "AGENTIC_ORG_DISK_ALERT_PERCENT";
/// Default host disk usage threshold percentage above which the lead is alerted (`> 85%`).
pub const DEFAULT_DISK_ALERT_THRESHOLD_PERCENT: u8 = 85;
/// Critical escalation threshold that bypasses the normal alert cooldown once per incident.
const CRITICAL_DISK_PERCENT: u8 = 95;
/// Percentage drop below the alert threshold required to clear an active alert incident.
const DISK_ALERT_HYSTERESIS_PERCENT: u8 = 5;

/// Prefix for sibling O(1) eviction staging directories inside `<agent>/cache/`.
const EVICT_STAGING_PREFIX: &str = ".cargo-target-evict-";

/// Periodic background sweep interval for build-cache bounds and host disk health checks.
pub(crate) const DEFAULT_BUILD_CACHE_SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Minimum interval between repeated host-disk alerts while usage remains above threshold.
pub(crate) const DEFAULT_DISK_ALERT_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

/// Resolves the configured total agent build-cache cap from [`BUILD_CACHE_MAX_BYTES_ENV`].
pub(crate) fn configured_build_cache_max_bytes() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| {
        parse_build_cache_max_bytes(std::env::var(BUILD_CACHE_MAX_BYTES_ENV).ok().as_deref())
    })
}

pub(crate) fn parse_build_cache_max_bytes(raw: Option<&str>) -> u64 {
    raw.and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|cap| *cap > 0)
        .unwrap_or(DEFAULT_BUILD_CACHE_MAX_BYTES)
}

/// Resolves the configured host disk alert threshold from [`DISK_ALERT_THRESHOLD_PERCENT_ENV`].
pub(crate) fn configured_disk_alert_threshold_percent() -> u8 {
    static THRESHOLD: OnceLock<u8> = OnceLock::new();
    *THRESHOLD.get_or_init(|| {
        parse_disk_alert_threshold_percent(
            std::env::var(DISK_ALERT_THRESHOLD_PERCENT_ENV)
                .ok()
                .as_deref(),
        )
    })
}

pub(crate) fn parse_disk_alert_threshold_percent(raw: Option<&str>) -> u8 {
    raw.and_then(|s| s.trim().parse::<u8>().ok())
        .filter(|pct| (1..=99).contains(pct))
        .unwrap_or(DEFAULT_DISK_ALERT_THRESHOLD_PERCENT)
}

/// Summary of one build-cache cap enforcement sweep.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct BuildCacheSweepReport {
    pub scanned_agents: usize,
    pub total_bytes_before: u64,
    pub total_bytes_after: u64,
    pub freed_bytes: u64,
    pub evicted_incremental: usize,
    pub evicted_agents: usize,
    pub skipped_active: usize,
}

/// Outcome of one host-disk threshold evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiskCheckOutcome {
    Healthy { used_percent: u8 },
    AlertSent { used_percent: u8, critical: bool },
    AlertSuppressed { used_percent: u8 },
    AlertDeferred { used_percent: u8 },
}

#[derive(Debug, Default)]
struct DiskAlertState {
    active: bool,
    critical_alerted: bool,
    last_alert_at: Option<Instant>,
}

struct AgentCacheEntry {
    employee_id: String,
    cache_dir: SafeDirHandle,
    target_dir: SafeDirHandle,
    incremental_paths: Vec<Vec<OsString>>,
    size_bytes: u64,
    last_modified: SystemTime,
}

/// Enforces the office's aggregate agent Cargo build-cache cap and monitors host disk usage.
pub(crate) struct BuildCacheGuard {
    office: Arc<Office>,
    sessions: Arc<SessionManager>,
    chat_svc: Arc<ChatService>,
    max_cache_bytes: u64,
    disk_alert_percent: u8,
    alert_cooldown: Duration,
    alert_state: Mutex<DiskAlertState>,
    stop_wake: (Mutex<bool>, Condvar),
}

impl BuildCacheGuard {
    pub(crate) fn new(
        office: Arc<Office>,
        sessions: Arc<SessionManager>,
        chat_svc: Arc<ChatService>,
    ) -> Self {
        Self::with_limits(
            office,
            sessions,
            chat_svc,
            configured_build_cache_max_bytes(),
            configured_disk_alert_threshold_percent(),
            DEFAULT_DISK_ALERT_COOLDOWN,
        )
    }

    pub(crate) fn with_limits(
        office: Arc<Office>,
        sessions: Arc<SessionManager>,
        chat_svc: Arc<ChatService>,
        max_cache_bytes: u64,
        disk_alert_percent: u8,
        alert_cooldown: Duration,
    ) -> Self {
        Self {
            office,
            sessions,
            chat_svc,
            max_cache_bytes: max_cache_bytes.max(1),
            disk_alert_percent: disk_alert_percent.clamp(1, 99),
            alert_cooldown,
            alert_state: Mutex::new(DiskAlertState::default()),
            stop_wake: (Mutex::new(false), Condvar::new()),
        }
    }

    /// Wakes the background build-cache and disk-monitor loop for prompt shutdown.
    pub(crate) fn notify_stop(&self) {
        let (lock, cvar) = &self.stop_wake;
        let mut wake = lock.lock().unwrap_or_else(|e| e.into_inner());
        *wake = true;
        cvar.notify_all();
    }

    /// Runs one combined build-cache cap sweep followed by a host disk usage check.
    pub(crate) fn sweep_and_check_disk(&self, stop: Option<&AtomicBool>) {
        let cache = self.enforce_cache_cap(stop);
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return;
        }
        if let Some(usage) = self.measure_host_disk_usage() {
            let _ = self.check_disk_and_alert_at(usage, cache.total_bytes_after, Instant::now());
        }
    }

    /// Enforces `max_cache_bytes` across all per-agent `cache/cargo-target` directories in this
    /// office: cleans stale staging directories, prunes `*/incremental` subdirectories on strictly
    /// idle agents via O(1) `renameat` staging, then LRU-evicts oldest idle agent caches until
    /// total usage is within budget.
    pub(crate) fn enforce_cache_cap(&self, stop: Option<&AtomicBool>) -> BuildCacheSweepReport {
        let mut report = BuildCacheSweepReport::default();
        let Ok(uid) = effective_uid() else {
            return report;
        };
        let agents_root_path = self
            .office
            .durable_root()
            .join("local")
            .join("offices")
            .join(&self.office.info().office_id)
            .join("agents");
        let Ok(agents_root) = SafeDirHandle::open(&agents_root_path, uid) else {
            return report;
        };

        let mut entries = scan_agent_caches(&agents_root, uid, stop);
        report.scanned_agents = entries.len();
        report.total_bytes_before = entries
            .iter()
            .fold(0u64, |acc, e| acc.saturating_add(e.size_bytes));
        let mut total_bytes = report.total_bytes_before;

        // Phase 1: prune leftover `*/incremental` directories discovered unlocked during scan.
        // Agents with no `incremental/` dirs skip `try_with_build_cache_idle` completely; agents
        // with matches run only O(1) `openat` + `renameat` on those known paths (zero `readdir`).
        for entry in &mut entries {
            if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                report.total_bytes_after = total_bytes;
                return report;
            }
            if entry.incremental_paths.is_empty() {
                continue;
            }
            let staged = self
                .sessions
                .try_with_build_cache_idle(&entry.employee_id, || {
                    stage_subdirs_for_eviction(
                        &entry.cache_dir,
                        &entry.target_dir,
                        &entry.incremental_paths,
                        uid,
                    )
                });
            if let Some(Some((stage_name, stage_dir))) = staged {
                let freed = drain_staging_dir(&entry.cache_dir, &stage_name, &stage_dir, stop);
                if freed > 0 {
                    let delta = freed.min(entry.size_bytes);
                    entry.size_bytes = entry.size_bytes.saturating_sub(delta);
                    total_bytes = total_bytes.saturating_sub(delta);
                    report.freed_bytes = report.freed_bytes.saturating_add(freed);
                    report.evicted_incremental += 1;
                }
            }
        }

        if total_bytes <= self.max_cache_bytes {
            report.total_bytes_after = total_bytes;
            if report.freed_bytes > 0 {
                eprintln!(
                    "agentic-org-office: pruned incremental Cargo caches across {} agent(s), freed {} (total {} / cap {})",
                    report.evicted_incremental,
                    format_bytes(report.freed_bytes),
                    format_bytes(total_bytes),
                    format_bytes(self.max_cache_bytes),
                );
            }
            return report;
        }

        // Phase 2: LRU eviction of strictly idle agent caches (oldest mtime first, tie-broken by ID).
        entries.sort_by(|a, b| {
            a.last_modified
                .cmp(&b.last_modified)
                .then_with(|| a.employee_id.cmp(&b.employee_id))
        });

        for entry in &mut entries {
            if total_bytes <= self.max_cache_bytes {
                break;
            }
            if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                break;
            }
            if entry.size_bytes == 0 {
                continue;
            }
            let staged = self
                .sessions
                .try_with_build_cache_idle(&entry.employee_id, || {
                    stage_all_for_eviction(&entry.cache_dir, &entry.target_dir, uid)
                });
            match staged {
                None => {
                    report.skipped_active += 1;
                }
                Some(Some((stage_name, stage_dir))) => {
                    let freed = drain_staging_dir(&entry.cache_dir, &stage_name, &stage_dir, stop);
                    if freed > 0 {
                        let delta = freed.min(entry.size_bytes);
                        entry.size_bytes = entry.size_bytes.saturating_sub(delta);
                        total_bytes = total_bytes.saturating_sub(delta);
                        report.freed_bytes = report.freed_bytes.saturating_add(freed);
                        report.evicted_agents += 1;
                    }
                }
                Some(None) => {}
            }
        }

        report.total_bytes_after = total_bytes;
        if report.freed_bytes > 0 {
            eprintln!(
                "agentic-org-office: bounded agent Cargo caches (evicted {} agent(s), {} incremental), freed {} (now {} / cap {})",
                report.evicted_agents,
                report.evicted_incremental,
                format_bytes(report.freed_bytes),
                format_bytes(total_bytes),
                format_bytes(self.max_cache_bytes),
            );
        }
        report
    }

    fn measure_host_disk_usage(&self) -> Option<FilesystemUsage> {
        let durable = filesystem_usage(self.office.durable_root()).ok();
        let runtime = filesystem_usage(self.office.runtime_root()).ok();
        match (durable, runtime) {
            (Some(a), Some(b)) => Some(if b.used_percent() > a.used_percent() {
                b
            } else {
                a
            }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Evaluates host disk usage against `disk_alert_percent` with cooldown, hysteresis, and
    /// critical (`>= 95%`) escalation, alerting the lead when usage exceeds the threshold.
    pub(crate) fn check_disk_and_alert_at(
        &self,
        usage: FilesystemUsage,
        cache_bytes: u64,
        now: Instant,
    ) -> DiskCheckOutcome {
        let used_percent = usage.used_percent();
        if used_percent <= self.disk_alert_percent {
            if used_percent
                <= self
                    .disk_alert_percent
                    .saturating_sub(DISK_ALERT_HYSTERESIS_PERCENT)
            {
                let mut state = self.alert_state.lock().unwrap_or_else(|e| e.into_inner());
                state.active = false;
                state.critical_alerted = false;
            }
            return DiskCheckOutcome::Healthy { used_percent };
        }

        let critical = used_percent >= CRITICAL_DISK_PERCENT;
        let should_send = {
            let state = self.alert_state.lock().unwrap_or_else(|e| e.into_inner());
            !state.active
                || (critical && !state.critical_alerted)
                || state
                    .last_alert_at
                    .is_none_or(|last| now.saturating_duration_since(last) >= self.alert_cooldown)
        };
        if !should_send {
            return DiskCheckOutcome::AlertSuppressed { used_percent };
        }

        let office_id = self.office.info().office_id.clone();
        let severity = if critical { "CRITICAL" } else { "WARNING" };
        let subject = format!(
            "[{severity}] Host disk {used_percent}% full on office {office_id} (threshold >{}%)",
            self.disk_alert_percent
        );
        let body = format!(
            "Host disk usage on office `{office_id}` reached {used_percent}% (threshold >{}%).\n\
             - Available: {} of {} total\n\
             - Agent Cargo build caches: {} (cap {})\n\
             Action: inspect active task worktrees, build caches, and host logs to avoid backup or deploy failures.",
            self.disk_alert_percent,
            format_bytes(usage.available_bytes),
            format_bytes(usage.total_bytes),
            format_bytes(cache_bytes),
            format_bytes(self.max_cache_bytes),
        );
        eprintln!(
            "agentic-org-office: {subject} — available {} / {}, build caches {} / cap {}",
            format_bytes(usage.available_bytes),
            format_bytes(usage.total_bytes),
            format_bytes(cache_bytes),
            format_bytes(self.max_cache_bytes),
        );

        let delivered = self
            .chat_svc
            .send_system_alert_to_owner(KIND_DISK_ALERT, subject, body);
        if !delivered {
            return DiskCheckOutcome::AlertDeferred { used_percent };
        }
        let mut state = self.alert_state.lock().unwrap_or_else(|e| e.into_inner());
        state.active = true;
        state.last_alert_at = Some(now);
        if critical {
            state.critical_alerted = true;
        }
        DiskCheckOutcome::AlertSent {
            used_percent,
            critical,
        }
    }
}

/// Spawns the background build-cache cap and host-disk monitoring loop.
pub(crate) fn spawn_build_cache_loop(
    guard: Arc<BuildCacheGuard>,
    stop: Arc<AtomicBool>,
    interval: Duration,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("build-cache-guard".into())
        .spawn(move || {
            let wait_for = interval.max(Duration::from_secs(1));
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                guard.sweep_and_check_disk(Some(&stop));
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (lock, cvar) = &guard.stop_wake;
                let mut wake = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !*wake && !stop.load(Ordering::SeqCst) {
                    let (next, _) = cvar
                        .wait_timeout(wake, wait_for)
                        .unwrap_or_else(|e| e.into_inner());
                    wake = next;
                }
                *wake = false;
            }
        })
        .ok()
}

fn next_staging_name() -> OsString {
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    OsString::from(format!(
        "{EVICT_STAGING_PREFIX}{}-{seq}",
        std::process::id()
    ))
}

fn scan_agent_caches(
    agents_root: &SafeDirHandle,
    uid: u32,
    stop: Option<&AtomicBool>,
) -> Vec<AgentCacheEntry> {
    let Ok(agent_names) = agents_root.list_entry_names() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in agent_names {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let Some(employee_id) = name.to_str() else {
            continue;
        };
        if employee_id.is_empty()
            || employee_id == "."
            || employee_id == ".."
            || employee_id.contains('/')
        {
            continue;
        }
        let Ok(agent_dir) = agents_root.open_child(&name, uid) else {
            continue;
        };
        let Ok(cache_dir) = agent_dir.open_child(OsStr::new("cache"), uid) else {
            continue;
        };
        sweep_stale_staging_dirs(&cache_dir, uid, stop);
        let Ok(target_dir) = cache_dir.open_child(OsStr::new("cargo-target"), uid) else {
            continue;
        };
        let Ok(stats) = target_dir.measure_tree(stop) else {
            continue;
        };
        let incremental_paths = target_dir
            .find_named_subdir_paths(OsStr::new("incremental"), 2, stop)
            .unwrap_or_default();
        out.push(AgentCacheEntry {
            employee_id: employee_id.to_owned(),
            cache_dir,
            target_dir,
            incremental_paths,
            size_bytes: stats.total_bytes,
            last_modified: stats.newest_mtime,
        });
    }
    out
}

fn sweep_stale_staging_dirs(cache_dir: &SafeDirHandle, uid: u32, stop: Option<&AtomicBool>) {
    let Ok(names) = cache_dir.list_entry_names() else {
        return;
    };
    for name in names {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        if !name
            .to_str()
            .is_some_and(|s| s.starts_with(EVICT_STAGING_PREFIX))
        {
            continue;
        }
        if let Ok(stage_dir) = cache_dir.open_child(&name, uid) {
            let _ = drain_staging_dir(cache_dir, &name, &stage_dir, stop);
        }
    }
}

fn stage_subdirs_for_eviction(
    cache_dir: &SafeDirHandle,
    target_dir: &SafeDirHandle,
    rel_paths: &[Vec<OsString>],
    uid: u32,
) -> Option<(OsString, SafeDirHandle)> {
    let stage_name = next_staging_name();
    let stage_dir = cache_dir.create_private_child(&stage_name, uid).ok()?;
    let moved = target_dir
        .stage_relative_subdirs_into(rel_paths, &stage_dir)
        .unwrap_or(0);
    if moved == 0 {
        let _ = cache_dir.remove_empty_child_dir(&stage_name);
        return None;
    }
    Some((stage_name, stage_dir))
}

fn stage_all_for_eviction(
    cache_dir: &SafeDirHandle,
    target_dir: &SafeDirHandle,
    uid: u32,
) -> Option<(OsString, SafeDirHandle)> {
    let stage_name = next_staging_name();
    let stage_dir = cache_dir.create_private_child(&stage_name, uid).ok()?;
    let moved = target_dir.stage_all_entries_into(&stage_dir).unwrap_or(0);
    if moved == 0 {
        let _ = cache_dir.remove_empty_child_dir(&stage_name);
        return None;
    }
    Some((stage_name, stage_dir))
}

fn drain_staging_dir(
    cache_dir: &SafeDirHandle,
    stage_name: &OsStr,
    stage_dir: &SafeDirHandle,
    stop: Option<&AtomicBool>,
) -> u64 {
    let freed = stage_dir.remove_all_entries(stop).unwrap_or(0);
    let _ = cache_dir.remove_empty_child_dir(stage_name);
    freed
}

fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    if bytes >= GIB {
        format!("{:.1} GiB ({bytes} bytes)", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB ({bytes} bytes)", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB ({bytes} bytes)", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
#[path = "build_cache_tests.rs"]
mod tests;
