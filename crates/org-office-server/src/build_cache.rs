//! Bounded per-agent Cargo build-cache LRU sweeper and host disk-pressure alerts (`TASK-333.86`).
//!
//! Keeps `<durable>/local/offices/<office_id>/agents/<employee_id>/cache/cargo-target` within a
//! configured total byte budget by pruning leftover `*/incremental` directories on idle agents and
//! evicting the least-recently-used idle agent caches first (preserving active turns/leases and
//! never following symlinks). When host disk usage exceeds the configured threshold (default `85%`),
//! alerts the organization lead via an urgent `disk_alert` Problem notice from Tess (which also
//! replicates from satellite worker hosts to HQ).

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use org_office::Office;
use org_office_sessions::SessionManager;
use org_platform::fs::{filesystem_usage, FilesystemUsage};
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

/// Periodic background sweep interval for build-cache bounds and host disk health checks.
pub(crate) const DEFAULT_BUILD_CACHE_SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Minimum interval between repeated host-disk alerts while usage remains above threshold.
pub(crate) const DEFAULT_DISK_ALERT_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);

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
    target_dir: PathBuf,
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
    /// office: first prunes stale `*/incremental` subdirectories on idle agents, then evicts the
    /// least-recently-used idle agent caches until total usage is within budget.
    pub(crate) fn enforce_cache_cap(&self, stop: Option<&AtomicBool>) -> BuildCacheSweepReport {
        let agents_root = self
            .office
            .durable_root()
            .join("local")
            .join("offices")
            .join(&self.office.info().office_id)
            .join("agents");
        let mut report = BuildCacheSweepReport::default();
        if !is_real_non_symlink_dir(&agents_root) {
            return report;
        }

        let mut entries = scan_agent_caches(&agents_root);
        report.scanned_agents = entries.len();
        report.total_bytes_before = entries
            .iter()
            .fold(0u64, |acc, e| acc.saturating_add(e.size_bytes));
        let mut total_bytes = report.total_bytes_before;

        // Phase 1: prune leftover `*/incremental` directories on idle agents regardless of cap
        // (eliminates legacy pre-`CARGO_INCREMENTAL=0` bloat without invalidating compiled deps).
        for entry in &mut entries {
            if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                report.total_bytes_after = total_bytes;
                return report;
            }
            if self.sessions.has_active_turn_or_lease(&entry.employee_id) {
                continue;
            }
            let freed = prune_incremental_dirs(&entry.target_dir);
            if freed > 0 {
                entry.size_bytes = entry.size_bytes.saturating_sub(freed);
                total_bytes = total_bytes.saturating_sub(freed);
                report.freed_bytes = report.freed_bytes.saturating_add(freed);
                report.evicted_incremental += 1;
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

        // Phase 2: LRU eviction of idle agent caches (oldest mtime first, tie-broken by ID).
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
            if self.sessions.has_active_turn_or_lease(&entry.employee_id) {
                report.skipped_active += 1;
                continue;
            }
            let freed = clear_dir_contents_no_follow(&entry.target_dir);
            if freed > 0 {
                let delta = freed.min(entry.size_bytes);
                entry.size_bytes = entry.size_bytes.saturating_sub(delta);
                total_bytes = total_bytes.saturating_sub(delta);
                report.freed_bytes = report.freed_bytes.saturating_add(freed);
                report.evicted_agents += 1;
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

fn has_traversal_or_dot(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}

fn is_real_non_symlink_dir(path: &Path) -> bool {
    if has_traversal_or_dot(path) {
        return false;
    }
    let norm: PathBuf = path.components().collect();
    fs::symlink_metadata(&norm)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

fn scan_agent_caches(agents_root: &Path) -> Vec<AgentCacheEntry> {
    let Ok(entries) = fs::read_dir(agents_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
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
        let agent_dir = agents_root.join(&name);
        if !is_real_non_symlink_dir(&agent_dir) {
            continue;
        }
        let cache_dir = agent_dir.join("cache");
        if !is_real_non_symlink_dir(&cache_dir) {
            continue;
        }
        let target_dir = cache_dir.join("cargo-target");
        if !is_real_non_symlink_dir(&target_dir) {
            continue;
        }
        let (size_bytes, last_modified) = dir_size_and_mtime_no_follow(&target_dir);
        out.push(AgentCacheEntry {
            employee_id: employee_id.to_owned(),
            target_dir,
            size_bytes,
            last_modified,
        });
    }
    out
}

/// Computes total file bytes and most-recent mtime inside `root` without following symlinks.
fn dir_size_and_mtime_no_follow(root: &Path) -> (u64, SystemTime) {
    let norm: PathBuf = root.components().collect();
    let Ok(root_meta) = fs::symlink_metadata(&norm) else {
        return (0, SystemTime::UNIX_EPOCH);
    };
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return (0, SystemTime::UNIX_EPOCH);
    }
    let mut newest = root_meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let mut total = 0u64;
    let mut stack = vec![norm];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ty = meta.file_type();
            if ty.is_symlink() {
                continue;
            }
            if let Ok(modified) = meta.modified() {
                if modified > newest {
                    newest = modified;
                }
            }
            if ty.is_dir() {
                stack.push(path);
            } else if ty.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    (total, newest)
}

/// Removes `<profile>/incremental` and `<triple>/<profile>/incremental` directories inside a real
/// `cargo-target` directory without following symlinks, returning freed file bytes.
fn prune_incremental_dirs(target_dir: &Path) -> u64 {
    if !is_real_non_symlink_dir(target_dir) {
        return 0;
    }
    let mut candidates = Vec::new();
    collect_incremental_dirs(target_dir, 0, &mut candidates);
    let mut freed = 0u64;
    for dir in candidates {
        if !is_real_non_symlink_dir(&dir) {
            continue;
        }
        let removed = clear_dir_contents_no_follow(&dir);
        if fs::remove_dir(&dir).is_ok() {
            freed = freed.saturating_add(removed);
        }
    }
    freed
}

fn collect_incremental_dirs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_real_non_symlink_dir(&path) {
            continue;
        }
        if entry.file_name() == OsStr::new("incremental") {
            out.push(path);
        } else if depth < 2 {
            collect_incremental_dirs(&path, depth + 1, out);
        }
    }
}

/// Deletes every entry inside `dir` (preserving `dir` itself and its permissions) without ever
/// following symlinks, returning the sum of removed regular file sizes.
fn clear_dir_contents_no_follow(dir: &Path) -> u64 {
    if !is_real_non_symlink_dir(dir) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let ty = meta.file_type();
        if ty.is_symlink() {
            let _ = fs::remove_file(&path);
        } else if ty.is_dir() {
            freed = freed.saturating_add(clear_dir_contents_no_follow(&path));
            let _ = fs::remove_dir(&path);
        } else if ty.is_file() && fs::remove_file(&path).is_ok() {
            freed = freed.saturating_add(meta.len());
        }
    }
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
