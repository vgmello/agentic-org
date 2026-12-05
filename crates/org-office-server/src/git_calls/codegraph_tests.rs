use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::codegraph::{seed_dir_for_repo, seed_or_refresh_with_binary};

fn write_stub_codegraph(dir: &Path, log_file: &Path) -> PathBuf {
    let script = dir.join("codegraph-stub.sh");
    let body = format!(
        r#"#!/bin/sh
set -eu
echo "TELEM=${{CODEGRAPH_TELEMETRY:-unset}} DNT=${{DO_NOT_TRACK:-unset}} ARGS=$*" >> "{log}"
sub="$1"
shift
while [ "$#" -gt 1 ]; do shift; done
wt="$1"
mkdir -p "$wt/.codegraph"
printf '*\n' > "$wt/.codegraph/.gitignore"
if [ "$sub" = "init" ]; then
  printf 'SEED_DB_FROM_INIT' > "$wt/.codegraph/codegraph.db"
elif [ "$sub" = "sync" ]; then
  printf 'SYNCED' >> "$wt/.codegraph/codegraph.db"
fi
"#,
        log = log_file.display()
    );
    fs::write(&script, body).expect("write stub codegraph");
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).expect("chmod stub");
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
    let in_flight = Arc::new(Mutex::new(HashSet::new()));

    // 1. First clone has no seed yet -> runs `init --local-only --yes` with telemetry off and
    //    publishes `<repo>.codegraph-seed/codegraph.db`.
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt1,
        &[],
        &in_flight,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read_to_string(wt1.join(".codegraph/codegraph.db")).unwrap(),
        "SEED_DB_FROM_INIT"
    );
    assert_eq!(
        fs::read_to_string(wt1.join(".codegraph/.gitignore")).unwrap(),
        "*\n"
    );
    assert_eq!(
        fs::read_to_string(seed_dir.join("codegraph.db")).unwrap(),
        "SEED_DB_FROM_INIT"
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
        &in_flight,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read_to_string(wt2.join(".codegraph/codegraph.db")).unwrap(),
        "SEED_DB_FROM_INITSYNCED"
    );

    // 3. Reused clone already has `.codegraph/codegraph.db` -> runs incremental `sync --quiet`.
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt2,
        &[wt1],
        &in_flight,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read_to_string(wt2.join(".codegraph/codegraph.db")).unwrap(),
        "SEED_DB_FROM_INITSYNCEDSYNCED"
    );

    let log = fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "expected 1 init + 2 sync calls: {lines:?}");
    assert!(
        lines[0].contains("TELEM=0 DNT=1 ARGS=init --local-only --yes"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("TELEM=0 DNT=1 ARGS=sync --quiet"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("TELEM=0 DNT=1 ARGS=sync --quiet"),
        "{}",
        lines[2]
    );
    assert!(in_flight.lock().unwrap().is_empty());
}

#[test]
fn seeds_from_clean_sibling_worktree_when_repo_seed_missing_and_skips_active_wal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-1");
    let sib_wal = root.join("sib-wal");
    let sib_clean = root.join("sib-clean");
    let wt_new = root.join("wt-new");
    for d in [&sib_wal, &sib_clean, &wt_new] {
        fs::create_dir_all(d.join(".codegraph")).unwrap();
    }
    fs::write(sib_wal.join(".codegraph/codegraph.db"), "DIRTY_WAL_DB").unwrap();
    fs::write(sib_wal.join(".codegraph/codegraph.db-wal"), "unflushed").unwrap();
    fs::write(sib_clean.join(".codegraph/codegraph.db"), "CLEAN_SIB_DB").unwrap();
    let in_flight = Arc::new(Mutex::new(HashSet::new()));

    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt_new,
        &[sib_wal, sib_clean],
        &in_flight,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert_eq!(
        fs::read_to_string(wt_new.join(".codegraph/codegraph.db")).unwrap(),
        "CLEAN_SIB_DBSYNCED"
    );
    assert_eq!(
        fs::read_to_string(seed_dir.join("codegraph.db")).unwrap(),
        "CLEAN_SIB_DBSYNCED"
    );
}

#[test]
fn symlinked_codegraph_dir_or_db_fails_closed_without_touching_outside_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let log_file = root.join("invocations.log");
    let stub = write_stub_codegraph(&root, &log_file);
    let seed_dir = seed_dir_for_repo(&root.join("runtime"), "off-1", "repo-1");
    fs::create_dir_all(&seed_dir).unwrap();
    fs::write(seed_dir.join("codegraph.db"), "SEED_CONTENT").unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let wt = root.join("wt-symlink");
    fs::create_dir_all(&wt).unwrap();
    org_platform::fs::create_symlink(&outside, &wt.join(".codegraph")).unwrap();

    let in_flight = Arc::new(Mutex::new(HashSet::new()));
    seed_or_refresh_with_binary(
        &stub,
        &seed_dir,
        &wt,
        &[],
        &in_flight,
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    assert!(
        !outside.join("codegraph.db").exists(),
        "must never follow symlinked .codegraph outside worktree"
    );
    assert!(
        !log_file.exists(),
        "stub must not run for symlinked .codegraph"
    );
}
