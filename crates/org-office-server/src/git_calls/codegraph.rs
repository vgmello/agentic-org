//! Automatic `.codegraph/` seeding and incremental refresh on `worktree.prepare` and Turn-1
//! pre-prepare (`TASK-458`).
//!
//! Keeps `crates/org-git` focused purely on Git and avoids holding the bare-repository lock while
//! indexing. Uses a per-repository seed database under the office-private protected directory
//! (`<runtime>/<office_id>/protected/codegraph-seeds/<repo_id>/codegraph.db`) so seeding never
//! mutates `<runtime>/<office_id>/repositories/` (which drives warm-session sandbox digests) and
//! stays inaccessible to sandboxed agents. Each fresh isolated clone atomically copies the seed
//! and runs incremental `codegraph sync`, so Turn 1 has a complete index in ~2s instead of ~90s.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use super::redaction::scrub_git_log_text;

const DEFAULT_CODEGRAPH_CANDIDATES: &[&str] =
    &["/usr/local/bin/codegraph", "/opt/homebrew/bin/codegraph"];
const CODEGRAPH_DIR_NAME: &str = ".codegraph";
const CODEGRAPH_DB_NAME: &str = "codegraph.db";
const CODEGRAPH_WAL_NAME: &str = "codegraph.db-wal";
const CODEGRAPH_GITIGNORE: &[u8] = b"*\n";
const SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const INIT_SYNC_WAIT: Duration = Duration::from_secs(5);
const INIT_BG_TIMEOUT: Duration = Duration::from_secs(300);
const SEED_REFRESH_AGE: Duration = Duration::from_secs(15 * 60);
const POLL_STEP: Duration = Duration::from_millis(50);
const MAX_STDERR_BYTES: u64 = 4_096;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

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
/// always fails closed on symlinks inside the agent-writable worktree.
pub(super) fn seed_or_refresh_worktree(
    runtime_root: &Path,
    office_id: &str,
    repository_id: &str,
    worktree_path: &Path,
    sibling_worktrees: &[PathBuf],
    in_flight: &Arc<Mutex<HashSet<PathBuf>>>,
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
        in_flight,
        INIT_SYNC_WAIT,
        SYNC_TIMEOUT,
    );
}

pub(super) fn seed_or_refresh_with_binary(
    codegraph_bin: &Path,
    seed_dir: &Path,
    worktree_path: &Path,
    sibling_worktrees: &[PathBuf],
    in_flight: &Arc<Mutex<HashSet<PathBuf>>>,
    init_sync_wait: Duration,
    sync_timeout: Duration,
) {
    let Ok(wt_meta) = fs::symlink_metadata(worktree_path) else {
        return;
    };
    if !wt_meta.file_type().is_dir() {
        return;
    }
    let Some(cg_dir) = ensure_real_codegraph_dir(worktree_path) else {
        return;
    };
    let Some(guard) = InFlightGuard::try_acquire(in_flight, worktree_path.to_path_buf()) else {
        return;
    };

    let wt_db = cg_dir.join(CODEGRAPH_DB_NAME);
    let seed_db = seed_dir.join(CODEGRAPH_DB_NAME);

    if is_real_nonempty_file(&wt_db) {
        if run_codegraph_sync(codegraph_bin, worktree_path, sync_timeout)
            && seed_needs_refresh(&seed_db)
        {
            publish_seed_from_worktree(&cg_dir, seed_dir);
        }
        return;
    }

    if let Some((source_db, from_sibling)) =
        find_seed_db(&seed_db, sibling_worktrees, worktree_path)
    {
        if copy_file_atomic(&source_db, &wt_db).is_ok() {
            if run_codegraph_sync(codegraph_bin, worktree_path, sync_timeout) {
                if seed_needs_refresh(&seed_db) {
                    publish_seed_from_worktree(&cg_dir, seed_dir);
                }
            } else if from_sibling && !is_real_nonempty_file(&seed_db) {
                let _ = publish_seed_file(&source_db, seed_dir);
            }
            return;
        }
    }

    run_cold_codegraph_init(
        codegraph_bin,
        worktree_path,
        &cg_dir,
        seed_dir,
        guard,
        init_sync_wait,
    );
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

/// Creates `<worktree>/.codegraph` and writes `.gitignore` (`*\n`), refusing any symlink at either
/// path.
fn ensure_real_codegraph_dir(worktree_path: &Path) -> Option<PathBuf> {
    let cg_dir = worktree_path.join(CODEGRAPH_DIR_NAME);
    match fs::symlink_metadata(&cg_dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&cg_dir).ok()?;
        }
        Err(_) => return None,
    }
    let gitignore = cg_dir.join(".gitignore");
    match fs::symlink_metadata(&gitignore) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let tmp = unique_tmp_path(&cg_dir, ".gitignore");
            if fs::write(&tmp, CODEGRAPH_GITIGNORE).is_err()
                || fs::rename(&tmp, &gitignore).is_err()
            {
                let _ = fs::remove_file(&tmp);
            }
        }
        Err(_) => return None,
    }
    Some(cg_dir)
}

fn is_real_nonempty_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file() && meta.len() > 0)
}

fn has_nonempty_wal(cg_dir: &Path) -> bool {
    fs::symlink_metadata(cg_dir.join(CODEGRAPH_WAL_NAME))
        .is_ok_and(|meta| !meta.file_type().is_file() || meta.len() > 0)
}

fn seed_needs_refresh(seed_db: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(seed_db) else {
        return true;
    };
    if !meta.file_type().is_file() || meta.len() == 0 {
        return true;
    }
    meta.modified()
        .ok()
        .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
        .is_none_or(|age| age >= SEED_REFRESH_AGE)
}

fn find_seed_db(
    seed_db: &Path,
    sibling_worktrees: &[PathBuf],
    current_worktree: &Path,
) -> Option<(PathBuf, bool)> {
    if is_real_nonempty_file(seed_db) {
        return Some((seed_db.to_path_buf(), false));
    }
    for sib in sibling_worktrees {
        if sib == current_worktree {
            continue;
        }
        let sib_cg = sib.join(CODEGRAPH_DIR_NAME);
        if !fs::symlink_metadata(&sib_cg).is_ok_and(|m| m.file_type().is_dir()) {
            continue;
        }
        let sib_db = sib_cg.join(CODEGRAPH_DB_NAME);
        if is_real_nonempty_file(&sib_db) && !has_nonempty_wal(&sib_cg) {
            return Some((sib_db, true));
        }
    }
    None
}

fn publish_seed_from_worktree(cg_dir: &Path, seed_dir: &Path) {
    let wt_db = cg_dir.join(CODEGRAPH_DB_NAME);
    if is_real_nonempty_file(&wt_db) && !has_nonempty_wal(cg_dir) {
        let _ = publish_seed_file(&wt_db, seed_dir);
    }
}

fn publish_seed_file(src_db: &Path, seed_dir: &Path) -> std::io::Result<()> {
    ensure_private_seed_dir(seed_dir)?;
    copy_file_atomic(src_db, &seed_dir.join(CODEGRAPH_DB_NAME))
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

fn copy_file_atomic(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(dst) {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::other(
                "refusing to overwrite symlink codegraph database",
            ));
        }
    }
    let parent = dst
        .parent()
        .ok_or_else(|| std::io::Error::other("missing destination parent"))?;
    let tmp = unique_tmp_path(parent, CODEGRAPH_DB_NAME);
    if let Err(err) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn unique_tmp_path(dir: &Path, stem: &str) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()))
}

fn spawn_codegraph(
    codegraph_bin: &Path,
    args: &[&str],
    worktree_path: &Path,
) -> std::io::Result<Child> {
    Command::new(codegraph_bin)
        .args(args)
        .arg(worktree_path)
        .env("CODEGRAPH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
}

fn run_codegraph_sync(codegraph_bin: &Path, worktree_path: &Path, timeout: Duration) -> bool {
    let mut child = match spawn_codegraph(codegraph_bin, &["sync", "--quiet"], worktree_path) {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "agentic-org-office: codegraph sync spawn failed: {}",
                scrub_git_log_text(&err.to_string())
            );
            return false;
        }
    };
    match wait_child_bounded(&mut child, timeout) {
        Ok(Some(status)) if status.success() => true,
        Ok(Some(status)) => {
            let detail = read_bounded_stderr(&mut child);
            eprintln!(
                "agentic-org-office: codegraph sync exited with {status}: {}",
                scrub_git_log_text(&detail)
            );
            false
        }
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("agentic-org-office: codegraph sync timed out");
            false
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!(
                "agentic-org-office: codegraph sync wait failed: {}",
                scrub_git_log_text(&err.to_string())
            );
            false
        }
    }
}

fn run_cold_codegraph_init(
    codegraph_bin: &Path,
    worktree_path: &Path,
    cg_dir: &Path,
    seed_dir: &Path,
    guard: InFlightGuard,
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
    match wait_child_bounded(&mut child, sync_wait) {
        Ok(Some(status)) => {
            if status.success() {
                publish_seed_from_worktree(cg_dir, seed_dir);
            } else {
                let detail = read_bounded_stderr(&mut child);
                eprintln!(
                    "agentic-org-office: codegraph init exited with {status}: {}",
                    scrub_git_log_text(&detail)
                );
            }
        }
        Ok(None) => {
            let bg_cg_dir = cg_dir.to_path_buf();
            let bg_seed_dir = seed_dir.to_path_buf();
            let (tx, rx) = std::sync::mpsc::sync_channel::<(Child, InFlightGuard)>(1);
            let spawn = std::thread::Builder::new()
                .name("org-codegraph-seed".into())
                .spawn(move || {
                    let Ok((mut child, _guard)) = rx.recv() else {
                        return;
                    };
                    match wait_child_bounded(&mut child, INIT_BG_TIMEOUT) {
                        Ok(Some(status)) if status.success() => {
                            publish_seed_from_worktree(&bg_cg_dir, &bg_seed_dir);
                        }
                        Ok(Some(status)) => {
                            let detail = read_bounded_stderr(&mut child);
                            eprintln!(
                                "agentic-org-office: background codegraph init exited with {status}: {}",
                                scrub_git_log_text(&detail)
                            );
                        }
                        Ok(None) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            eprintln!("agentic-org-office: background codegraph init timed out");
                        }
                        Err(err) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            eprintln!(
                                "agentic-org-office: background codegraph init wait failed: {}",
                                scrub_git_log_text(&err.to_string())
                            );
                        }
                    }
                });
            match spawn {
                Ok(_) => {
                    if let Err(std::sync::mpsc::SendError((mut orphan, _))) =
                        tx.send((child, guard))
                    {
                        let _ = orphan.kill();
                        let _ = orphan.wait();
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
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
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = Instant::now() + budget;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(remaining.min(POLL_STEP));
    }
}

fn read_bounded_stderr(child: &mut Child) -> String {
    let Some(mut stderr) = child.stderr.take() else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = (&mut stderr).take(MAX_STDERR_BYTES).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).trim().to_owned()
}
