use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::codegraph::{
    read_verified_sqlite_db_bounded, seed_dir_for_repo, seed_or_refresh_with_binary,
    CodegraphTracker,
};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

fn sqlite_bytes(suffix: &[u8]) -> Vec<u8> {
    let mut out = SQLITE_MAGIC.to_vec();
    out.extend_from_slice(suffix);
    out
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod stub");
}

fn mkfifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo available");
    assert!(status.success(), "mkfifo failed for {}", path.display());
}

fn write_stub_codegraph(dir: &Path, log_file: &Path) -> PathBuf {
    let script = dir.join("codegraph-stub.sh");
    let body = format!(
        r#"#!/bin/sh
set -eu
echo "NODAEMON=${{CODEGRAPH_NO_DAEMON:-unset}} TELEM=${{CODEGRAPH_TELEMETRY:-unset}} DNT=${{DO_NOT_TRACK:-unset}} ARGS=$*" >> "{log}"
sub="$1"
shift
while [ "$#" -gt 1 ]; do shift; done
wt="$1"
mkdir -p "$wt/.codegraph"
printf '*\n' > "$wt/.codegraph/.gitignore"
if [ "$sub" = "init" ]; then
  printf 'SQLite format 3\0SEED_DB_FROM_INIT' > "$wt/.codegraph/codegraph.db"
elif [ "$sub" = "sync" ]; then
  printf 'SYNCED' >> "$wt/.codegraph/codegraph.db"
fi
"#,
        log = log_file.display()
    );
    fs::write(&script, body).expect("write stub codegraph");
    make_executable(&script);
    script
}

#[test]
fn cold_init_publishes_seed_and_second_clone_seeds_plus_incremental_syncs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-1");
    assert_eq!(
        seed_dir,
        root.join("runtime/off-1/protected/codegraph-seeds/repo-1")
    );
    let wt1 = root.join("wt-1");
    let wt2 = root.join("wt-2");
    fs::create_dir_all(&wt1).unwrap();
    fs::create_dir_all(&wt2).unwrap();
    let tracker = CodegraphTracker::new();

    // 1. First clone has no seed yet -> runs `init --local-only --yes` with telemetry/daemon off
    //    and publishes `<seed_dir>/codegraph.db`.
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt1,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read(wt1.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"SEED_DB_FROM_INIT")
    );
    assert_eq!(
        fs::read_to_string(wt1.join(".codegraph/.gitignore")).unwrap(),
        "*\n"
    );
    assert_eq!(
        fs::read(seed_dir.join("codegraph.db")).unwrap(),
        sqlite_bytes(b"SEED_DB_FROM_INIT")
    );
    let uid = org_platform::fs::effective_uid().unwrap();
    org_platform::fs::verify_owner_only_dir(&root.join("runtime/off-1/protected"), uid).unwrap();
    org_platform::fs::verify_owner_only_dir(&seed_dir, uid).unwrap();

    // 2. Second fresh isolated clone copies the seed DB and runs `sync --quiet` (no cold `init`!).
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt2,
        std::slice::from_ref(&wt1),
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read(wt2.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"SEED_DB_FROM_INITSYNCED")
    );

    // 3. Reused clone already has `.codegraph/codegraph.db` -> runs incremental `sync --quiet`.
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt2,
        &[wt1],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read(wt2.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"SEED_DB_FROM_INITSYNCEDSYNCED")
    );

    let log = fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "expected 1 init + 2 sync calls: {lines:?}");
    assert!(
        lines[0].contains("NODAEMON=1 TELEM=0 DNT=1 ARGS=init --local-only --yes"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("NODAEMON=1 TELEM=0 DNT=1 ARGS=sync --quiet"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("NODAEMON=1 TELEM=0 DNT=1 ARGS=sync --quiet"),
        "{}",
        lines[2]
    );
    assert_eq!(tracker.in_flight_count(), 0);
}

#[test]
fn seeds_from_clean_sibling_and_rejects_wal_journal_locks_and_non_sqlite_poison() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-1");

    let sib_wal = root.join("sib-wal");
    let sib_journal = root.join("sib-journal");
    let sib_writer = root.join("sib-writer");
    let sib_daemon = root.join("sib-daemon");
    let sib_poison = root.join("sib-poison");
    let sib_clean = root.join("sib-clean");
    let wt_new = root.join("wt-new");
    for d in [
        &sib_wal,
        &sib_journal,
        &sib_writer,
        &sib_daemon,
        &sib_poison,
        &sib_clean,
        &wt_new,
    ] {
        fs::create_dir_all(d.join(".codegraph")).unwrap();
    }

    fs::write(
        sib_wal.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"DIRTY_WAL"),
    )
    .unwrap();
    fs::write(sib_wal.join(".codegraph/codegraph.db-wal"), b"unflushed").unwrap();

    fs::write(
        sib_journal.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"DIRTY_JOURNAL"),
    )
    .unwrap();
    fs::write(
        sib_journal.join(".codegraph/codegraph.db-journal"),
        b"rollback",
    )
    .unwrap();

    fs::write(
        sib_writer.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"WRITER_LOCKED"),
    )
    .unwrap();
    fs::write(sib_writer.join(".codegraph/writer.pid"), b"12345").unwrap();

    fs::write(
        sib_daemon.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"DAEMON_LOCKED"),
    )
    .unwrap();
    fs::write(sib_daemon.join(".codegraph/daemon.pid"), b"54321").unwrap();

    fs::write(
        sib_poison.join(".codegraph/codegraph.db"),
        b"NOT_A_SQLITE_FILE_POISON_PAYLOAD",
    )
    .unwrap();

    fs::write(
        sib_clean.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"CLEAN_SIB_DB"),
    )
    .unwrap();

    let tracker = CodegraphTracker::new();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_new,
        &[
            sib_wal,
            sib_journal,
            sib_writer,
            sib_daemon,
            sib_poison,
            sib_clean,
        ],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read(wt_new.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_SIB_DBSYNCED")
    );
    assert_eq!(
        fs::read(seed_dir.join("codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_SIB_DBSYNCED")
    );
}

#[test]
fn symlinked_codegraph_dir_db_or_gitignore_fails_closed_for_src_and_dst() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-1");
    fs::create_dir_all(&seed_dir).unwrap();
    fs::write(seed_dir.join("codegraph.db"), sqlite_bytes(b"SEED_CONTENT")).unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let outside_secret = outside.join("secret.db");
    fs::write(&outside_secret, sqlite_bytes(b"HOST_SECRET_EXFIL")).unwrap();
    let outside_target = outside.join("target.db");
    fs::write(&outside_target, b"UNTOUCHED_TARGET").unwrap();

    let tracker = CodegraphTracker::new();

    // 1. Symlinked `.codegraph` directory on destination worktree -> fail closed.
    let wt_dir_link = root.join("wt-dir-link");
    fs::create_dir_all(&wt_dir_link).unwrap();
    org_platform::fs::create_symlink(&outside, &wt_dir_link.join(".codegraph")).unwrap();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_dir_link,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert!(!outside.join("codegraph.db").exists());
    assert!(!log_file.exists());

    // 2. Symlinked `.codegraph/codegraph.db` on destination worktree -> fail closed without
    //    overwriting or executing on outside target.
    let wt_db_link = root.join("wt-db-link");
    fs::create_dir_all(wt_db_link.join(".codegraph")).unwrap();
    org_platform::fs::create_symlink(&outside_target, &wt_db_link.join(".codegraph/codegraph.db"))
        .unwrap();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_db_link,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(fs::read(&outside_target).unwrap(), b"UNTOUCHED_TARGET");
    assert!(!log_file.exists());

    // 3. Symlinked `.codegraph/.gitignore` on destination worktree -> fail closed.
    let wt_gi_link = root.join("wt-gi-link");
    fs::create_dir_all(wt_gi_link.join(".codegraph")).unwrap();
    org_platform::fs::create_symlink(&outside_target, &wt_gi_link.join(".codegraph/.gitignore"))
        .unwrap();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_gi_link,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(fs::read(&outside_target).unwrap(), b"UNTOUCHED_TARGET");
    assert!(!log_file.exists());

    // 4. Symlinked `codegraph.db` in sibling source -> refused; never exfiltrated into shared seed
    //    or next worktree.
    let fresh_seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-exfil");
    let sib_evil = root.join("sib-evil");
    fs::create_dir_all(sib_evil.join(".codegraph")).unwrap();
    org_platform::fs::create_symlink(&outside_secret, &sib_evil.join(".codegraph/codegraph.db"))
        .unwrap();
    let wt_victim = root.join("wt-victim");
    fs::create_dir_all(&wt_victim).unwrap();
    seed_or_refresh_with_binary(
        &stub,
        &fresh_seed_dir,
        &wt_victim,
        &[sib_evil],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let victim_db = fs::read(wt_victim.join(".codegraph/codegraph.db")).unwrap();
    assert_eq!(victim_db, sqlite_bytes(b"SEED_DB_FROM_INIT"));
    assert!(!victim_db
        .windows(b"HOST_SECRET_EXFIL".len())
        .any(|w| w == b"HOST_SECRET_EXFIL"));
}

#[test]
fn fifo_at_codegraph_db_src_or_dst_fails_closed_without_blocking() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-fifo");
    let tracker = CodegraphTracker::new();

    // 1. FIFO as sibling source `codegraph.db` -> skipped immediately (no blocking open), falls
    //    back cleanly to cold init on the new worktree.
    let sib_fifo = root.join("sib-fifo");
    fs::create_dir_all(sib_fifo.join(".codegraph")).unwrap();
    mkfifo(&sib_fifo.join(".codegraph/codegraph.db"));

    let wt_ok = root.join("wt-ok");
    fs::create_dir_all(&wt_ok).unwrap();
    let start = Instant::now();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_ok,
        &[sib_fifo],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "FIFO sibling source must not block"
    );
    assert_eq!(
        fs::read(wt_ok.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"SEED_DB_FROM_INIT")
    );

    // 2. FIFO as destination `codegraph.db` -> fails closed immediately without blocking or
    //    spawning `codegraph`.
    let wt_dst_fifo = root.join("wt-dst-fifo");
    fs::create_dir_all(wt_dst_fifo.join(".codegraph")).unwrap();
    mkfifo(&wt_dst_fifo.join(".codegraph/codegraph.db"));
    let log_before = fs::read_to_string(&log_file).unwrap();
    let start = Instant::now();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_dst_fifo,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "FIFO destination must not block"
    );
    assert_eq!(fs::read_to_string(&log_file).unwrap(), log_before);
}

#[test]
fn oversized_codegraph_db_is_rejected_by_bounded_reader() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".codegraph")).unwrap();
    let ok_bytes = sqlite_bytes(&[b'x'; 48]);
    assert_eq!(ok_bytes.len(), 64);
    fs::write(root.join(".codegraph/codegraph.db"), &ok_bytes).unwrap();
    assert_eq!(
        read_verified_sqlite_db_bounded(&root, Path::new(".codegraph/codegraph.db"), 64).unwrap(),
        ok_bytes
    );

    let big_bytes = sqlite_bytes(&[b'x'; 49]);
    assert_eq!(big_bytes.len(), 65);
    fs::write(root.join(".codegraph/codegraph.db"), &big_bytes).unwrap();
    assert!(
        read_verified_sqlite_db_bounded(&root, Path::new(".codegraph/codegraph.db"), 64).is_err()
    );
}

#[test]
fn large_stderr_output_exceeding_pipe_buffer_does_not_deadlock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let noisy_stub = root.join("codegraph-noisy.sh");
    // Emits > 256 KiB to stderr (4x Linux 64 KiB pipe buffer) before writing DB and exiting 0.
    let body = r#"#!/bin/sh
set -eu
sub="$1"
shift
while [ "$#" -gt 1 ]; do shift; done
wt="$1"
dd if=/dev/zero bs=1024 count=256 2>/dev/null | tr '\0' 'E' >&2
mkdir -p "$wt/.codegraph"
if [ "$sub" = "init" ]; then
  printf 'SQLite format 3\0NOISY_OK' > "$wt/.codegraph/codegraph.db"
elif [ "$sub" = "sync" ]; then
  printf 'SYNCED' >> "$wt/.codegraph/codegraph.db"
fi
"#;
    fs::write(&noisy_stub, body).unwrap();
    make_executable(&noisy_stub);

    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-noisy");
    let wt = root.join("wt-noisy");
    fs::create_dir_all(&wt).unwrap();
    let tracker = CodegraphTracker::new();

    let start = Instant::now();
    seed_or_refresh_with_binary(
        &noisy_stub,
        &seed_dir,
        &wt,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "256 KiB stderr must drain concurrently without deadlocking"
    );
    assert_eq!(
        fs::read(wt.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"NOISY_OK")
    );
    assert_eq!(
        fs::read(seed_dir.join("codegraph.db")).unwrap(),
        sqlite_bytes(b"NOISY_OK")
    );
}

#[test]
fn tracker_drop_kills_and_reaps_background_cold_init_child_promptly() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let pid_file = root.join("child.pid");
    let slow_stub = root.join("codegraph-slow.sh");
    let body = format!(
        r#"#!/bin/sh
set -eu
echo $$ > "{pid}"
exec sleep 60
"#,
        pid = pid_file.display()
    );
    fs::write(&slow_stub, body).unwrap();
    make_executable(&slow_stub);

    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-slow");
    let wt = root.join("wt-slow");
    fs::create_dir_all(&wt).unwrap();

    let tracker = CodegraphTracker::new();
    seed_or_refresh_with_binary(
        &slow_stub,
        &seed_dir,
        &wt,
        &[],
        &tracker,
        Duration::from_millis(150),
        Duration::from_secs(5),
    );
    // Wait briefly until the stub has written its PID.
    let pid_deadline = Instant::now() + Duration::from_secs(2);
    while !pid_file.exists() && Instant::now() < pid_deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let child_pid: String = fs::read_to_string(&pid_file)
        .expect("stub wrote PID")
        .trim()
        .to_owned();
    assert!(!child_pid.is_empty());

    // Dropping the tracker must signal shutdown, kill/reap the child, and join promptly.
    let drop_start = Instant::now();
    drop(tracker);
    assert!(
        drop_start.elapsed() < Duration::from_secs(3),
        "CodegraphTracker drop must kill and reap background init promptly"
    );

    // Child process must no longer be alive.
    let alive = Command::new("kill")
        .args(["-0", &child_pid])
        .status()
        .expect("kill -0 runs")
        .success();
    assert!(
        !alive,
        "background codegraph init child {child_pid} survived tracker drop"
    );
}

#[test]
fn sync_failed_corrupt_sibling_or_seed_never_poisons_cache_and_recovers_via_cold_init() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = root.join("codegraph-corrupt-reject.sh");
    let body = format!(
        r#"#!/bin/sh
set -eu
sub="$1"
shift
while [ "$#" -gt 1 ]; do shift; done
wt="$1"
echo "SUB=$sub" >> "{log}"
mkdir -p "$wt/.codegraph"
if [ "$sub" = "sync" ]; then
  if grep -a -q "CORRUPT_BODY" "$wt/.codegraph/codegraph.db" 2>/dev/null; then
    echo "sqlite database disk image is malformed" >&2
    exit 1
  fi
  printf 'SYNCED' >> "$wt/.codegraph/codegraph.db"
elif [ "$sub" = "init" ]; then
  printf 'SQLite format 3\0CLEAN_COLD_INIT' > "$wt/.codegraph/codegraph.db"
fi
"#,
        log = log_file.display()
    );
    fs::write(&stub, body).unwrap();
    make_executable(&stub);

    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-poison-sync");
    let sib_corrupt = root.join("sib-corrupt");
    fs::create_dir_all(sib_corrupt.join(".codegraph")).unwrap();
    // Valid 16-byte SQLite header with corrupt body that causes `codegraph sync` to fail.
    fs::write(
        sib_corrupt.join(".codegraph/codegraph.db"),
        sqlite_bytes(b"CORRUPT_BODY"),
    )
    .unwrap();

    let wt_new = root.join("wt-new");
    fs::create_dir_all(&wt_new).unwrap();
    let tracker = CodegraphTracker::new();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_new,
        &[sib_corrupt],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    // Sibling DB must NOT poison seed_dir; corrupt copy is removed and clean cold init succeeds.
    assert_eq!(
        fs::read(wt_new.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_COLD_INIT")
    );
    assert_eq!(
        fs::read(seed_dir.join("codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_COLD_INIT")
    );

    // A pre-existing corrupt cached seed DB is also invalidated on sync failure and recovered.
    fs::write(seed_dir.join("codegraph.db"), sqlite_bytes(b"CORRUPT_BODY")).unwrap();
    let wt_from_bad_seed = root.join("wt-bad-seed");
    fs::create_dir_all(&wt_from_bad_seed).unwrap();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_from_bad_seed,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read(wt_from_bad_seed.join(".codegraph/codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_COLD_INIT")
    );
    assert_eq!(
        fs::read(seed_dir.join("codegraph.db")).unwrap(),
        sqlite_bytes(b"CLEAN_COLD_INIT")
    );
}

#[test]
fn spawn_codegraph_clears_host_environment_to_minimal_allowlist() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let env_dump = root.join("child.env");
    let stub = root.join("codegraph-env.sh");
    let body = format!(
        r#"#!/bin/sh
set -eu
env > "{dump}"
while [ "$#" -gt 1 ]; do shift; done
wt="$1"
mkdir -p "$wt/.codegraph"
printf 'SQLite format 3\0ENV_OK' > "$wt/.codegraph/codegraph.db"
"#,
        dump = env_dump.display()
    );
    fs::write(&stub, body).unwrap();
    make_executable(&stub);

    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-env");
    let wt = root.join("wt-env");
    fs::create_dir_all(&wt).unwrap();
    let tracker = CodegraphTracker::new();
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt,
        &[],
        &tracker,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );

    let dumped = fs::read_to_string(&env_dump).expect("stub dumped child env");
    let expected_path = org_platform::confinement::fixed_git_path_dirs().join(":");
    let mut vars = std::collections::BTreeMap::new();
    for line in dumped.lines() {
        if let Some((k, v)) = line.split_once('=') {
            vars.insert(k.to_owned(), v.to_owned());
        }
    }
    assert_eq!(
        vars.get("PATH").map(String::as_str),
        Some(expected_path.as_str())
    );
    assert_eq!(
        vars.get("CODEGRAPH_NO_DAEMON").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        vars.get("CODEGRAPH_TELEMETRY").map(String::as_str),
        Some("0")
    );
    assert_eq!(vars.get("DO_NOT_TRACK").map(String::as_str), Some("1"));
    assert!(vars.get("TMPDIR").is_some_and(|v| !v.is_empty()));
    assert!(!vars.contains_key("HOME"), "host HOME leaked: {vars:?}");
    assert!(
        !vars.contains_key("CARGO_MANIFEST_DIR"),
        "host CARGO_MANIFEST_DIR leaked: {vars:?}"
    );
    assert!(
        !vars.contains_key("ORG_OFFICE_HOME"),
        "host ORG_OFFICE_HOME leaked: {vars:?}"
    );
    let allowed = [
        "CODEGRAPH_NO_DAEMON",
        "CODEGRAPH_TELEMETRY",
        "DO_NOT_TRACK",
        "PATH",
        "TMPDIR",
        "PWD",
        "SHLVL",
        "_",
    ];
    for key in vars.keys() {
        assert!(
            allowed.contains(&key.as_str()),
            "unexpected ambient env var leaked into codegraph child: {key} (all={vars:?})"
        );
    }
}
