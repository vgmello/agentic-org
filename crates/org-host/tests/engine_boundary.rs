//! The engine boundary (ADR-0018 ENG-1) for the host:
//!
//! - inside `crates/org-host`, ZERO files may name the engine's crate (`rusqlite`) or hold SQL.
//!   The SQLite adapter lives in the separate `crates/org-host-sqlite` crate. Every Rust file
//!   of `crates/org-host` (library, tests, benches, examples, build script) is parsed with `syn`,
//!   and a path through `rusqlite`, a string literal that reads as an SQL statement, or a `.sql`
//!   file is a violation. The allowlist is empty: there is nothing in `org-host` to excuse.
//!
//! The detector's own cases are in `tests/engine_boundary/*.rs.txt`, which this scan
//! does not read (they are not `.rs` files), so the guard never has to excuse itself.

use std::path::Path;

#[path = "../../../tests/support/engine_boundary.rs"]
mod engine_boundary;

/// The separate SQLite adapter crate used to verify the detector is non-vacuous.
const EXTERNAL_ENGINE_ADAPTER: &str = "../org-host-sqlite/src";

/// Files in `crates/org-host` excused from the scan. It stays empty (ENG-1).
const ALLOWED: [&str; 0] = [];

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn only_the_sqlite_adapter_names_the_engine_or_holds_sql() {
    assert!(
        ALLOWED.is_empty(),
        "ENG-1 allows no file in org-host to reference the engine"
    );
    let (found, scanned) = engine_boundary::crate_violations(manifest(), &ALLOWED);
    // `crates/org-host` has well over a hundred Rust files.
    assert!(scanned > 80, "only {scanned} files were scanned");
    assert!(
        found.is_empty(),
        "inside crates/org-host, the engine is named or SQL is written: {found:#?}"
    );
}

#[test]
fn the_scan_finds_the_engine_and_its_sql_in_the_adapter() {
    engine_boundary::assert_adapter_detected(&manifest().join(EXTERNAL_ENGINE_ADAPTER));
}

#[test]
fn the_scan_reports_each_kind_of_violation() {
    engine_boundary::assert_fixture_violations(manifest());
}

#[test]
fn the_scan_lets_prose_and_ordinary_code_through() {
    engine_boundary::assert_clean_fixture(manifest());
}
