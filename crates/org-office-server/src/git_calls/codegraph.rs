//! Automatic `.codegraph/` seeding and incremental refresh on `worktree.prepare` and Turn-1
//! pre-prepare (`TASK-458`).
//!
//! Keeps `crates/org-git` focused purely on Git and avoids holding the bare-repository lock while
//! indexing. Uses a per-repository seed database under the office-private protected directory
//! (`<runtime>/<office_id>/protected/codegraph-seeds/<repo_id>/codegraph.db`) so seeding never
//! mutates `<runtime>/<office_id>/repositories/` (which drives warm-session sandbox digests) and
//! stays inaccessible to sandboxed agents. All reads and writes of agent-writable worktree paths
//! go through `org_platform::fs::{open_directory_beneath, open_regular_beneath,
//! write_regular_beneath}` with bounded reads, 16-byte SQLite header verification, and active
//! lock/journal guards so symlinks, FIFOs, oversized files, and mid-write/corrupt DBs fail closed.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::redaction::scrub_git_log_text;

const DEFAULT_CODEGRAPH_CANDIDATES: &[&str] =
    &["/usr/local/bin/codegraph", "/opt/homebrew/bin/codegraph"];
const CODEGRAPH_DIR_NAME: &str = ".codegraph";
const CODEGRAPH_DB_NAME: &str = "codegraph.db";
const CODEGRAPH_DB_REL: &str = ".codegraph/codegraph.db";
const CODEGRAPH_WAL_REL: &str = ".codegraph/codegraph.db-wal";
const CODEGRAPH_SHM_REL: &str = ".codegraph/codegraph.db-shm";
const CODEGRAPH_JOURNAL_REL: &str = ".codegraph/codegraph.db-journal";
const CODEGRAPH_GITIGNORE_REL: &str = ".codegraph/.gitignore";
const CODEGRAPH_WAL_NAME: &str = "codegraph.db-wal";
const CODEGRAPH_JOURNAL_NAME: &str = "codegraph.db-journal";
const CODEGRAPH_WRITER_PID: &str = "writer.pid";
const CODEGRAPH_DAEMON_PID: &str = "daemon.pid";
const CODEGRAPH_GITIGNORE: &[u8] = b"*\n";
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
const MAX_DB_BYTES: u64 = 256 * 1024 * 1024;
const SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const INIT_SYNC_WAIT: Duration = Duration::from_secs(5);
const INIT_BG_TIMEOUT: Duration = Duration::from_secs(300);
const SEED_REFRESH_AGE: Duration = Duration::from_secs(15 * 60);
const POLL_STEP: Duration = Duration::from_millis(50);
const MAX_STDERR_BYTES: u64 = 4_096;

/// Tracks in-flight CodeGraph seeding and background cold-init workers so dropping `GitService`
/// promptly stops and reaps any running `codegraph init` child instead of leaving orphans.
pub(super) struct CodegraphTracker {
    in_flight: Arc<Mutex<HashSet<PathBuf>>>,
    shutdown: Arc<AtomicBool>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl CodegraphTracker {
    pub(super) fn new() -> Self {
        Self {
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            shutdown: Arc::new(AtomicBool::new(false)),
            workers: Mutex::new(Vec::new()),
        }
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    fn register_worker(&self, handle: JoinHandle<()>) {
        let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }

    #[cfg(test)]
    pub(super) fn in_flight_count(&self) -> usize {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

impl Drop for CodegraphTracker {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let handles = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        for handle in handles {
            let _ = handle.join();
        }
    }
}

struct InFlightGuard {
    set: Arc<Mutex<HashSet<PathBuf>>>,
    path: PathBuf,
}

impl InFlightGuard {
    fn try_acquire(set: &Arc<Mutex<HashSet<PathBuf>>>, path: PathBuf) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(path.clone()).then(|| Self {
            set: Arc::clone(set),
            path,
        })
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = self.set.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.path);
    }
}

/// Drains a child's piped stderr concurrently so large stderr output can never deadlock the child
/// on a full OS pipe buffer, while retaining at most `MAX_STDERR_BYTES`.
struct BoundedStderr {
    handle: Option<JoinHandle<String>>,
}

impl BoundedStderr {
    fn start(child: &mut Child) -> Self {
        let Some(mut stderr) = child.stderr.take() else {
            return Self { handle: None };
        };
        let handle = std::thread::Builder::new()
            .name("org-codegraph-stderr".into())
            .spawn(move || {
                let mut buf = Vec::new();
                let _ = (&mut stderr).take(MAX_STDERR_BYTES).read_to_end(&mut buf);
                let _ = std::io::copy(&mut stderr, &mut std::io::sink());
                String::from_utf8_lossy(&buf).trim().to_owned()
            })
            .ok();
        Self { handle }
    }

    fn finish(mut self) -> String {
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

enum WaitOutcome {
    Exited(ExitStatus),
    TimedOut,
    Shutdown,
}

enum ExistingDb {
    Valid,
    Missing,
    Unsafe,
}

enum SyncOutcome {
    Ok,
    Failed,
    Aborted,
}

/// Returns the office-private per-repository CodeGraph seed directory under
/// `<runtime_root>/<office_id>/protected/codegraph-seeds/<repository_id>`.
pub(super) fn seed_dir_for_repo(
    runtime_root: &Path,
    office_id: &str,
    repository_id: &str,
) -> PathBuf {
    runtime_root
        .join(office_id)
        .join("protected")
        .join("codegraph-seeds")
        .join(repository_id)
}

/// Ensures `worktree_path/.codegraph` exists and seeds or incrementally refreshes its SQLite index.
///
/// Best-effort: never fails `worktree.prepare` if `codegraph` is absent or indexing fails, and
/// always fails closed on symlinks, FIFOs, oversized files, or non-SQLite databases.
pub(super) fn seed_or_refresh_worktree(
    runtime_root: &Path,
    office_id: &str,
    repository_id: &str,
    worktree_path: &Path,
    sibling_worktrees: &[PathBuf],
    tracker: &CodegraphTracker,
) {
    let Some(codegraph_bin) = resolve_pinned_codegraph(DEFAULT_CODEGRAPH_CANDIDATES) else {
        return;
    };
    let seed_dir = seed_dir_for_repo(runtime_root, office_id, repository_id);
    seed_or_refresh_with_binary(
        &codegraph_bin,
        &seed_dir,
        worktree_path,
        sibling_worktrees,
        tracker,
        INIT_SYNC_WAIT,
        SYNC_TIMEOUT,
    );
}

pub(super) fn seed_or_refresh_with_binary(
    codegraph_bin: &Path,
    seed_dir: &Path,
    worktree_path: &Path,
    sibling_worktrees: &[PathBuf],
    tracker: &CodegraphTracker,
    init_sync_wait: Duration,
    sync_timeout: Duration,
) {
    if tracker.is_shutdown() {
        return;
    }
    let Ok(wt_meta) = fs::symlink_metadata(worktree_path) else {
        return;
    };
    if !wt_meta.file_type().is_dir() {
        return;
    }
    if !ensure_real_codegraph_dir(worktree_path) {
        return;
    }
    let Some(guard) = InFlightGuard::try_acquire(&tracker.in_flight, worktree_path.to_path_buf())
    else {
        return;
    };

    let seed_db = seed_dir.join(CODEGRAPH_DB_NAME);
    match inspect_worktree_db(worktree_path) {
        ExistingDb::Valid => match run_codegraph_sync(
            codegraph_bin,
            worktree_path,
            sync_timeout,
            &tracker.shutdown,
        ) {
            SyncOutcome::Ok => {
                if seed_needs_refresh(&seed_db) {
                    publish_seed_from_worktree(worktree_path, seed_dir);
                }
                return;
            }
            SyncOutcome::Aborted => return,
            SyncOutcome::Failed => {
                if tracker.is_shutdown() || !remove_worktree_db_artifacts(worktree_path) {
                    return;
                }
            }
        },
        ExistingDb::Unsafe => return,
        ExistingDb::Missing => {}
    }

    if let Some((bytes, from_sibling)) =
        load_seed_db_bytes(seed_dir, sibling_worktrees, worktree_path)
    {
        if org_platform::fs::write_regular_beneath(
            worktree_path,
            Path::new(CODEGRAPH_DB_REL),
            &bytes,
        )
        .is_ok()
        {
            match run_codegraph_sync(
                codegraph_bin,
                worktree_path,
                sync_timeout,
                &tracker.shutdown,
            ) {
                SyncOutcome::Ok => {
                    if seed_needs_refresh(&seed_db) {
                        publish_seed_from_worktree(worktree_path, seed_dir);
                    }
                    return;
                }
                SyncOutcome::Aborted => {
                    if from_sibling {
                        let _ = remove_worktree_db_artifacts(worktree_path);
                    }
                    return;
                }
                SyncOutcome::Failed => {
                    // Never publish an unverified sibling DB into the shared seed cache. When a
                    // cached office seed itself fails sync, invalidate it and recover via a clean
                    // cold `codegraph init`.
                    if !from_sibling {
                        let _ = org_platform::fs::remove_regular_beneath(
                            seed_dir,
                            Path::new(CODEGRAPH_DB_NAME),
                        );
                    }
                    if tracker.is_shutdown() || !remove_worktree_db_artifacts(worktree_path) {
                        return;
                    }
                }
            }
        } else {
            // Destination `.codegraph/codegraph.db` could not be safely written (e.g. symlink/FIFO);
            // fail closed instead of falling back to `codegraph init`.
            return;
        }
    }

    run_cold_codegraph_init(
        codegraph_bin,
        worktree_path,
        seed_dir,
        guard,
        tracker,
        init_sync_wait,
    );
}

fn remove_worktree_db_artifacts(worktree_path: &Path) -> bool {
    [
        CODEGRAPH_DB_REL,
        CODEGRAPH_WAL_REL,
        CODEGRAPH_SHM_REL,
        CODEGRAPH_JOURNAL_REL,
    ]
    .iter()
    .all(|rel| org_platform::fs::remove_regular_beneath(worktree_path, Path::new(rel)).is_ok())
}

fn resolve_pinned_codegraph(candidates: &[&str]) -> Option<PathBuf> {
    let roots = org_platform::confinement::mcp_tool_roots();
    for raw in candidates {
        let path = Path::new(raw);
        if !roots.iter().any(|r| path.starts_with(r)) {
            continue;
        }
        let Some(canonical) = org_platform::fs::resolve_safe_executable_file(path) else {
            continue;
        };
        if roots.iter().any(|r| canonical.starts_with(r)) {
            return Some(canonical);
        }
    }
    None
}

/// Creates `<worktree>/.codegraph` and writes `.gitignore` (`*\n`) using `openat(..., O_NOFOLLOW)`
/// beneath `worktree_path`, refusing any symlink, FIFO, or non-regular `.gitignore`.
fn ensure_real_codegraph_dir(worktree_path: &Path) -> bool {
    let cg_dir = worktree_path.join(CODEGRAPH_DIR_NAME);
    match fs::create_dir(&cg_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return false,
    }
    if org_platform::fs::open_directory_beneath(worktree_path, Path::new(CODEGRAPH_DIR_NAME))
        .is_err()
    {
        return false;
    }
    match org_platform::fs::open_regular_beneath(worktree_path, Path::new(CODEGRAPH_GITIGNORE_REL))
    {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            org_platform::fs::write_regular_beneath(
                worktree_path,
                Path::new(CODEGRAPH_GITIGNORE_REL),
                CODEGRAPH_GITIGNORE,
            )
            .is_ok()
        }
        Err(_) => false,
    }
}

/// Inspects `<worktree>/.codegraph/codegraph.db` via `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and
/// verifies `S_ISREG` + SQLite header on the opened descriptor.
fn inspect_worktree_db(worktree_path: &Path) -> ExistingDb {
    let file =
        match org_platform::fs::open_regular_beneath(worktree_path, Path::new(CODEGRAPH_DB_REL)) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return ExistingDb::Missing,
            Err(_) => return ExistingDb::Unsafe,
        };
    let Ok(meta) = file.metadata() else {
        return ExistingDb::Unsafe;
    };
    if meta.len() == 0 {
        return ExistingDb::Missing;
    }
    if meta.len() < SQLITE_HEADER.len() as u64 || meta.len() > MAX_DB_BYTES {
        return ExistingDb::Unsafe;
    }
    let mut header = [0u8; 16];
    let mut reader = file;
    if reader.read_exact(&mut header).is_ok() && header == *SQLITE_HEADER {
        ExistingDb::Valid
    } else {
        ExistingDb::Unsafe
    }
}

/// Returns `true` if `<wt>/.codegraph` is not a real directory or holds any active WAL, rollback
/// journal, or `writer.pid`/`daemon.pid` lock file.
fn has_active_db_locks_or_journals(wt_root: &Path) -> bool {
    if org_platform::fs::open_directory_beneath(wt_root, Path::new(CODEGRAPH_DIR_NAME)).is_err() {
        return true;
    }
    let cg_dir = wt_root.join(CODEGRAPH_DIR_NAME);
    for journal in [CODEGRAPH_WAL_NAME, CODEGRAPH_JOURNAL_NAME] {
        match fs::symlink_metadata(cg_dir.join(journal)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Ok(meta) if meta.file_type().is_file() && meta.len() == 0 => {}
            _ => return true,
        }
    }
    for lock_file in [CODEGRAPH_WRITER_PID, CODEGRAPH_DAEMON_PID] {
        match fs::symlink_metadata(cg_dir.join(lock_file)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => return true,
        }
    }
    false
}

/// Opens `relative` beneath `root` without following symlinks or blocking on FIFOs, verifies
/// `S_ISREG`, enforces a strict `max_bytes` read cap (`take(max_bytes + 1)`), and checks the
/// 16-byte SQLite header on the opened handle.
pub(super) fn read_verified_sqlite_db_bounded(
    root: &Path,
    relative: &Path,
    max_bytes: u64,
) -> std::io::Result<Vec<u8>> {
    let file = org_platform::fs::open_regular_beneath(root, relative)?;
    let len = file.metadata()?.len();
    if len < SQLITE_HEADER.len() as u64 || len > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "codegraph database size out of bounds",
        ));
    }
    let mut buf = Vec::with_capacity(len as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() < SQLITE_HEADER.len()
        || buf.len() as u64 > max_bytes
        || &buf[..SQLITE_HEADER.len()] != SQLITE_HEADER
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "codegraph database failed header or size verification",
        ));
    }
    Ok(buf)
}

fn seed_needs_refresh(seed_db: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(seed_db) else {
        return true;
    };
    if !meta.file_type().is_file() || meta.len() < SQLITE_HEADER.len() as u64 {
        return true;
    }
    meta.modified()
        .ok()
        .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
        .is_none_or(|age| age >= SEED_REFRESH_AGE)
}

fn load_seed_db_bytes(
    seed_dir: &Path,
    sibling_worktrees: &[PathBuf],
    current_worktree: &Path,
) -> Option<(Vec<u8>, bool)> {
    if let Ok(bytes) =
        read_verified_sqlite_db_bounded(seed_dir, Path::new(CODEGRAPH_DB_NAME), MAX_DB_BYTES)
    {
        return Some((bytes, false));
    }
    for sib in sibling_worktrees {
        if sib == current_worktree || has_active_db_locks_or_journals(sib) {
            continue;
        }
        if let Ok(bytes) =
            read_verified_sqlite_db_bounded(sib, Path::new(CODEGRAPH_DB_REL), MAX_DB_BYTES)
        {
            return Some((bytes, true));
        }
    }
    None
}

fn publish_seed_from_worktree(worktree_path: &Path, seed_dir: &Path) {
    if has_active_db_locks_or_journals(worktree_path) {
        return;
    }
    let Ok(bytes) =
        read_verified_sqlite_db_bounded(worktree_path, Path::new(CODEGRAPH_DB_REL), MAX_DB_BYTES)
    else {
        return;
    };
    let _ = publish_seed_bytes(&bytes, seed_dir);
}

fn publish_seed_bytes(bytes: &[u8], seed_dir: &Path) -> std::io::Result<()> {
    ensure_private_seed_dir(seed_dir)?;
    org_platform::fs::write_regular_beneath(seed_dir, Path::new(CODEGRAPH_DB_NAME), bytes)
}

/// Ensures `seed_dir` and its `protected/codegraph-seeds` ancestors exist as real `0700`
/// directories without following symlinks.
fn ensure_private_seed_dir(seed_dir: &Path) -> std::io::Result<()> {
    let mut chain = Vec::new();
    let mut cur = seed_dir;
    for _ in 0..3 {
        chain.push(cur);
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    if !cur.is_dir() {
        fs::create_dir_all(cur)?;
    }
    for dir in chain.into_iter().rev() {
        match fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_dir() => {}
            Ok(_) => {
                return Err(std::io::Error::other(
                    "codegraph seed path is not a directory",
                ))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                org_platform::fs::create_owner_only_dir(dir)?;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn spawn_codegraph(
    codegraph_bin: &Path,
    args: &[&str],
    worktree_path: &Path,
) -> std::io::Result<Child> {
    let safe_path = org_platform::confinement::fixed_git_path_dirs().join(":");
    Command::new(codegraph_bin)
        .env_clear()
        .args(args)
        .arg(worktree_path)
        .env("PATH", safe_path)
        .env("TMPDIR", std::env::temp_dir())
        .env("CODEGRAPH_NO_DAEMON", "1")
        .env("CODEGRAPH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
}

fn kill_and_reap(child: &mut Child, stderr: BoundedStderr) {
    let _ = child.kill();
    let _ = child.wait();
    let _ = stderr.finish();
}

fn run_codegraph_sync(
    codegraph_bin: &Path,
    worktree_path: &Path,
    timeout: Duration,
    shutdown: &AtomicBool,
) -> SyncOutcome {
    let mut child = match spawn_codegraph(codegraph_bin, &["sync", "--quiet"], worktree_path) {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "agentic-org-office: codegraph sync spawn failed: {}",
                scrub_git_log_text(&err.to_string())
            );
            return SyncOutcome::Aborted;
        }
    };
    let stderr = BoundedStderr::start(&mut child);
    match wait_child_bounded(&mut child, timeout, shutdown) {
        Ok(WaitOutcome::Exited(status)) if status.success() => {
            let _ = stderr.finish();
            SyncOutcome::Ok
        }
        Ok(WaitOutcome::Exited(status)) => {
            let detail = stderr.finish();
            eprintln!(
                "agentic-org-office: codegraph sync exited with {status}: {}",
                scrub_git_log_text(&detail)
            );
            SyncOutcome::Failed
        }
        Ok(WaitOutcome::TimedOut) => {
            kill_and_reap(&mut child, stderr);
            eprintln!("agentic-org-office: codegraph sync timed out");
            SyncOutcome::Aborted
        }
        Ok(WaitOutcome::Shutdown) => {
            kill_and_reap(&mut child, stderr);
            SyncOutcome::Aborted
        }
        Err(err) => {
            kill_and_reap(&mut child, stderr);
            eprintln!(
                "agentic-org-office: codegraph sync wait failed: {}",
                scrub_git_log_text(&err.to_string())
            );
            SyncOutcome::Aborted
        }
    }
}

fn run_cold_codegraph_init(
    codegraph_bin: &Path,
    worktree_path: &Path,
    seed_dir: &Path,
    guard: InFlightGuard,
    tracker: &CodegraphTracker,
    sync_wait: Duration,
) {
    let mut child = match spawn_codegraph(
        codegraph_bin,
        &["init", "--local-only", "--yes"],
        worktree_path,
    ) {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "agentic-org-office: codegraph init spawn failed: {}",
                scrub_git_log_text(&err.to_string())
            );
            return;
        }
    };
    let stderr = BoundedStderr::start(&mut child);
    match wait_child_bounded(&mut child, sync_wait, &tracker.shutdown) {
        Ok(WaitOutcome::Exited(status)) => {
            let detail = stderr.finish();
            if status.success() {
                publish_seed_from_worktree(worktree_path, seed_dir);
            } else {
                eprintln!(
                    "agentic-org-office: codegraph init exited with {status}: {}",
                    scrub_git_log_text(&detail)
                );
            }
        }
        Ok(WaitOutcome::Shutdown) => {
            kill_and_reap(&mut child, stderr);
        }
        Ok(WaitOutcome::TimedOut) => {
            if tracker.is_shutdown() {
                kill_and_reap(&mut child, stderr);
                return;
            }
            let bg_wt = worktree_path.to_path_buf();
            let bg_seed_dir = seed_dir.to_path_buf();
            let bg_shutdown = Arc::clone(&tracker.shutdown);
            let (tx, rx) =
                std::sync::mpsc::sync_channel::<(Child, BoundedStderr, InFlightGuard)>(1);
            let spawn = std::thread::Builder::new()
                .name("org-codegraph-seed".into())
                .spawn(move || {
                    let Ok((mut child, stderr, _guard)) = rx.recv() else {
                        return;
                    };
                    match wait_child_bounded(&mut child, INIT_BG_TIMEOUT, &bg_shutdown) {
                        Ok(WaitOutcome::Exited(status)) if status.success() => {
                            let _ = stderr.finish();
                            publish_seed_from_worktree(&bg_wt, &bg_seed_dir);
                        }
                        Ok(WaitOutcome::Exited(status)) => {
                            let detail = stderr.finish();
                            eprintln!(
                                "agentic-org-office: background codegraph init exited with {status}: {}",
                                scrub_git_log_text(&detail)
                            );
                        }
                        Ok(WaitOutcome::TimedOut) => {
                            kill_and_reap(&mut child, stderr);
                            eprintln!("agentic-org-office: background codegraph init timed out");
                        }
                        Ok(WaitOutcome::Shutdown) => {
                            kill_and_reap(&mut child, stderr);
                        }
                        Err(err) => {
                            kill_and_reap(&mut child, stderr);
                            eprintln!(
                                "agentic-org-office: background codegraph init wait failed: {}",
                                scrub_git_log_text(&err.to_string())
                            );
                        }
                    }
                });
            match spawn {
                Ok(handle) => {
                    if let Err(std::sync::mpsc::SendError((mut orphan, orphan_stderr, _))) =
                        tx.send((child, stderr, guard))
                    {
                        kill_and_reap(&mut orphan, orphan_stderr);
                        let _ = handle.join();
                    } else {
                        tracker.register_worker(handle);
                    }
                }
                Err(_) => {
                    kill_and_reap(&mut child, stderr);
                }
            }
        }
        Err(err) => {
            kill_and_reap(&mut child, stderr);
            eprintln!(
                "agentic-org-office: codegraph init wait failed: {}",
                scrub_git_log_text(&err.to_string())
            );
        }
    }
}

fn wait_child_bounded(
    child: &mut Child,
    budget: Duration,
    shutdown: &AtomicBool,
) -> std::io::Result<WaitOutcome> {
    let deadline = Instant::now() + budget;
    loop {
        if shutdown.load(Ordering::Acquire) {
            return Ok(WaitOutcome::Shutdown);
        }
        if let Some(status) = child.try_wait()? {
            return Ok(WaitOutcome::Exited(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(WaitOutcome::TimedOut);
        }
        std::thread::sleep(remaining.min(POLL_STEP));
    }
}
