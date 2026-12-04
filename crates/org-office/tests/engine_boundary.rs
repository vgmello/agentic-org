//! The engine boundary (ADR-0018 ENG-1) for the office:
//!
//! - `rusqlite` is a dependency of `org-office-sqlite` and `org-host-sqlite` alone (never `org-office` or `org-host`);
//! - inside `crates/org-office`, zero Rust files (library, tests, benches, examples,
//!   build script) may name `rusqlite` or hold SQL, and zero `.sql` files may exist.
//!   The allowlist is empty: there is nothing in `org-office` to excuse.
//! - the control scan runs against `crates/org-office-sqlite/src` to prove the detector
//!   still recognizes `rusqlite` and SQL statements in the extracted adapter crate.
//!
//! The detector's own cases are in `tests/engine_boundary/*.rs.txt`, which this scan
//! does not read (they are not `.rs` files), so the guard never has to excuse itself.

use std::fs;
use std::path::{Path, PathBuf};

use engine_boundary::{files, ENGINE_CRATE};

#[path = "../../../tests/support/engine_boundary.rs"]
mod engine_boundary;

/// The extracted SQLite adapter crate relative to the workspace root.
const SQLITE_ADAPTER_SRC: &str = "crates/org-office-sqlite/src";

/// Files inside `crates/org-office` excused from the scan. It stays empty (ENG-1).
const ALLOWED: [&str; 0] = [];

fn workspace() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = here.parent().and_then(Path::parent);
    root.expect("crates/org-office is two folders below the workspace")
        .to_owned()
}

/// Whether a manifest line names the crate as a dependency: `rusqlite = ...`,
/// `rusqlite.workspace = true` or a `[dependencies.rusqlite]` table.
fn names_engine(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with('#') {
        return false;
    }
    let key = line.split(['=', '.', ' ']).next().unwrap_or("");
    let table = line.starts_with('[') && line.trim_end_matches(']').ends_with(".rusqlite");
    key == ENGINE_CRATE || table
}

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn only_the_dedicated_sqlite_adapter_crates_depend_on_the_engines_crate() {
    let root = workspace();
    let mut dependents = Vec::new();
    let manifests = files(&root, |name| name == "Cargo.toml");
    assert!(
        manifests.len() > 2,
        "the workspace's manifests were not found"
    );
    for manifest in manifests {
        // The workspace's own manifest only fixes the version its members use.
        if manifest.parent() == Some(root.as_path()) {
            continue;
        }
        let text = fs::read_to_string(&manifest).expect("a manifest");
        if text.lines().any(names_engine) {
            let folder = manifest.parent().expect("a manifest is in a folder");
            let folder = folder.strip_prefix(&root).expect("under the workspace");
            dependents.push(folder.to_str().expect("a UTF-8 path").replace('\\', "/"));
        }
    }
    dependents.sort();
    assert_eq!(
        dependents,
        ["crates/org-host-sqlite", "crates/org-office-sqlite"]
    );
}

#[test]
fn only_the_sqlite_adapter_names_the_engine_or_holds_sql() {
    assert!(
        ALLOWED.is_empty(),
        "ENG-1 allows no file in org-office to name rusqlite or hold SQL"
    );
    let (found, scanned) = engine_boundary::crate_violations(manifest(), &ALLOWED);
    // The crate has over a hundred Rust files; a scan that read only a handful lost its way.
    assert!(scanned > 40, "only {scanned} files were scanned");
    assert!(
        found.is_empty(),
        "crates/org-office must never name rusqlite or hold SQL: {found:#?}"
    );
}

#[test]
fn the_scan_finds_the_engine_and_its_sql_in_the_adapter() {
    engine_boundary::assert_adapter_detected(&workspace().join(SQLITE_ADAPTER_SRC));
}

#[test]
fn the_scan_reports_each_kind_of_violation() {
    engine_boundary::assert_fixture_violations(manifest());
}

#[test]
fn the_scan_lets_prose_and_ordinary_code_through() {
    engine_boundary::assert_clean_fixture(manifest());
}

#[test]
fn the_guard_recognizes_a_dependency_line() {
    for line in [
        "rusqlite.workspace = true",
        "rusqlite = \"0.42\"",
        "rusqlite = { version = \"=0.42.0\" }",
        "[dependencies.rusqlite]",
        "[target.'cfg(unix)'.dependencies.rusqlite]",
    ] {
        assert!(names_engine(line), "{line}");
    }
    for line in [
        "# rusqlite = \"1\"",
        "description = \"no rusqlite here\"",
        "rusqlite-extra = \"1\"",
    ] {
        assert!(!names_engine(line), "{line}");
    }
}
