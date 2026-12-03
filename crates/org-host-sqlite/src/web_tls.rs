//! The browser listener's TLS pair in the registry (`crate::web_tls`): one row, the chain and
//! who made the pair; the key is in the host's secrets under `tls.<pair_fp>`, never here.
//!
//! A new registry creates the table with the rest of its schema; a registry created before X7
//! gains it at open, as `browser_sessions` was added (`sessions::ensure_schema`): the table is
//! created only when it is missing, and a present one must match its DDL exactly, or the open
//! is refused with `Outdated`. `SCHEMA_VERSION` is unchanged. The `tls_pair` table of earlier
//! builds was never written and is not read, but every registry still has it (it stays in the
//! base schema): a build from before X7 requires it, so it can still open a registry this
//! build created (a downgrade), and the `web_tls_pair` it does not know is left alone.
//!
//! `tls.set` is journaled here too (X-02 §6.3): its stored results are `completed` and the one
//! stored refusal, `tls_key_mismatch` ([`TlsStored`]), which the shared journal type does not
//! carry.
use org_host::ports::host_store::web_tls::{Source, StoredPair, TlsLookup, TlsStored};
use org_host_control::ops::TlsRefusal;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::clock::{advance_clock, now};
use super::journal::{id_time, immediate, maintain, stored_row, Attempt, DAY};
use super::{Error, HostDb, SqliteResultExt};

pub(super) const TABLE_DDL: &str = r#"
CREATE TABLE web_tls_pair (
 id INTEGER PRIMARY KEY CHECK (id = 1),
 source TEXT NOT NULL CHECK (source IN ('made','supplied','local_ca')),
 cert_pem TEXT NOT NULL CHECK (length(cert_pem) BETWEEN 1 AND 65536),
 pair_fp BLOB NOT NULL CHECK (length(pair_fp) = 32),
 set_at_ms INTEGER NOT NULL
) STRICT"#;

/// Creates the table in a new registry's own creation transaction.
pub(super) fn create_schema(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(TABLE_DDL).db()?;
    Ok(())
}

/// Read-only when the table is present and matches; otherwise one IMMEDIATE transaction
/// rechecks and creates it. A mismatch refuses the open with `Outdated`.
pub(super) fn ensure_schema(db: &mut Connection) -> Result<(), Error> {
    let present = |db: &Connection| -> Result<bool, Error> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='web_tls_pair')",
            [],
            |r| r.get(0),
        )
        .db()
    };
    let require = |db: &Connection| {
        super::require_schema(db, TABLE_DDL).map_err(|e| match e {
            Error::Unsafe => super::outdated(db, TABLE_DDL),
            other => other,
        })
    };
    if present(db)? {
        return require(db);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    if !present(&tx)? {
        tx.execute_batch(TABLE_DDL).db()?;
    }
    require(&tx)?;
    tx.commit().db()?;
    Ok(())
}

fn write_pair(tx: &Transaction<'_>, pair: &StoredPair) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO web_tls_pair(id,source,cert_pem,pair_fp,set_at_ms) VALUES (1,?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET source=excluded.source, cert_pem=excluded.cert_pem,
         pair_fp=excluded.pair_fp, set_at_ms=excluded.set_at_ms",
        (
            pair.source.as_str(),
            &pair.cert_pem,
            &pair.pair_fp[..],
            pair.set_at_ms,
        ),
    )
    .db()?;
    Ok(())
}

fn tls_lookup(db: &Connection, op: &Attempt<'_>, now: i64) -> Result<TlsLookup, Error> {
    let Some((state, result)) = stored_row(db, op, now)? else {
        return Ok(TlsLookup::Vacant);
    };
    let stored: TlsStored = serde_json::from_str(&result).map_err(|_| Error::Unsafe)?;
    match (&*state, &stored) {
        ("completed", TlsStored::Completed { .. })
        | (
            "rejected",
            TlsStored::Rejected {
                refusal: TlsRefusal::TlsKeyMismatch,
            },
        ) => Ok(TlsLookup::Replay(stored)),
        _ => Err(Error::Unsafe),
    }
}

impl HostDb {
    /// The stored pair, if any.
    pub(crate) fn web_tls_pair(&self) -> Result<Option<StoredPair>, Error> {
        let db = self.connection.lock().map_err(|_| Error::Unsafe)?;
        let row = db
            .query_row(
                "SELECT source,cert_pem,pair_fp,set_at_ms FROM web_tls_pair WHERE id=1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .db()?;
        let Some((source, cert_pem, pair_fp, set_at_ms)) = row else {
            return Ok(None);
        };
        Ok(Some(StoredPair {
            source: Source::parse(&source).ok_or(Error::Unsafe)?,
            cert_pem,
            pair_fp: pair_fp.try_into().map_err(|_| Error::Unsafe)?,
            set_at_ms,
        }))
    }

    /// Replaces the stored pair (the host's start, or its own renewal).
    pub(crate) fn set_web_tls_pair(&self, pair: &StoredPair) -> Result<(), Error> {
        let mut db = self.connection.lock().map_err(|_| Error::Unsafe)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        write_pair(&tx, pair)?;
        tx.commit().db()?;
        Ok(())
    }

    /// `tls.set`'s journal lookup: a stored result of `op` replays.
    pub(crate) fn tls_set_lookup(
        &self,
        op: &Attempt<'_>,
        wall_ms: i64,
    ) -> Result<TlsLookup, Error> {
        let mut db = self.connection.lock().map_err(|_| Error::Unsafe)?;
        let tx = immediate(&mut db)?;
        let now = now(&tx, wall_ms)?;
        let decision = tls_lookup(&tx, op, now);
        advance_clock(&tx, now)?;
        tx.commit().db()?;
        decision
    }

    /// Journals `tls.set`'s `stored` result and, with a completed one, installs `pair`, in one
    /// transaction (`None`). A result another request stored meanwhile is returned instead
    /// (`Some`), and nothing is written.
    pub(crate) fn tls_set_write(
        &self,
        op: &Attempt<'_>,
        wall_ms: i64,
        stored: &TlsStored,
        pair: Option<&StoredPair>,
    ) -> Result<Option<TlsStored>, Error> {
        let valid = matches!(
            (stored, pair),
            (TlsStored::Completed { .. }, Some(_))
                | (
                    TlsStored::Rejected {
                        refusal: TlsRefusal::TlsKeyMismatch
                    },
                    None
                )
        );
        if !valid || op.kind != "tls.set" {
            return Err(Error::Unsafe);
        }
        let mut db = self.connection.lock().map_err(|_| Error::Unsafe)?;
        let tx = immediate(&mut db)?;
        let now = now(&tx, wall_ms)?;
        match tls_lookup(&tx, op, now) {
            Ok(TlsLookup::Vacant) => {}
            Ok(TlsLookup::Replay(existing)) => {
                advance_clock(&tx, now)?;
                tx.commit().db()?;
                return Ok(Some(existing));
            }
            Err(error) => {
                advance_clock(&tx, now)?;
                tx.commit().db()?;
                return Err(error);
            }
        }
        maintain(&tx, now)?;
        let state = match stored {
            TlsStored::Completed { .. } => "completed",
            _ => "rejected",
        };
        if let Some(pair) = pair {
            write_pair(&tx, pair)?;
        }
        let result = serde_json::to_string(stored).map_err(|_| Error::Unsafe)?;
        let expires = id_time(op.id)? + 30 * DAY;
        tx.execute(
            "INSERT INTO op_journal VALUES (?1,?2,?3,?4,?5,?6,?7)",
            (
                op.id,
                op.kind,
                &op.fingerprint,
                op.account,
                state,
                result,
                expires,
            ),
        )
        .db()?;
        tx.commit().db()?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    //! A registry created before X7 (with the unused `tls_pair` table and no `web_tls_pair`)
    //! still opens and gains the table; a `web_tls_pair` of another shape refuses the open.
    use rusqlite::OpenFlags;

    use super::super::tests::connection_for_test;
    use crate::sessions::tests::{sqlite, NoSecrets};
    use crate::{HostDb, DB};
    use org_host::ports::host_store::Error;

    fn raw_db(home: &std::path::Path) -> rusqlite::Connection {
        connection_for_test(home.join(DB), OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap()
    }
    fn tables(db: &rusqlite::Connection) -> Vec<String> {
        let mut names: Vec<String> = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name LIKE '%tls_pair'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        names.sort();
        names
    }
    const EARLIER: &str = "CREATE TABLE tls_pair (
 id INTEGER PRIMARY KEY CHECK (id = 1), cert_pem TEXT NOT NULL,
 pair_fp BLOB NOT NULL CHECK (length(pair_fp) = 32), set_at_ms INTEGER NOT NULL
) STRICT";

    #[test]
    fn a_registry_from_before_x7_opens_and_gains_the_table() {
        let (home, db) = sqlite();
        drop(db);
        raw_db(home.path())
            .execute_batch("DROP TABLE web_tls_pair;")
            .unwrap();
        assert_eq!(tables(&raw_db(home.path())), ["tls_pair"]);
        super::super::require_schema(&raw_db(home.path()), EARLIER).unwrap();
        let db = HostDb::open(home.path(), &NoSecrets).unwrap();
        assert!(db.web_tls_pair().unwrap().is_none());
        drop(db);
        assert_eq!(tables(&raw_db(home.path())), ["tls_pair", "web_tls_pair"]);
        // Opening again changes nothing.
        drop(HostDb::open(home.path(), &NoSecrets).unwrap());
        assert_eq!(tables(&raw_db(home.path())), ["tls_pair", "web_tls_pair"]);
    }

    /// A downgrade: a build from before X7 requires its `tls_pair` table exactly as it was,
    /// and tolerates tables it does not know; a registry this build creates has both.
    #[test]
    fn a_registry_this_build_creates_keeps_the_table_earlier_builds_require() {
        let (home, db) = sqlite();
        drop(db);
        let raw = raw_db(home.path());
        assert_eq!(tables(&raw), ["tls_pair", "web_tls_pair"]);
        super::super::require_schema(&raw, EARLIER).unwrap();
    }

    #[test]
    fn a_web_tls_table_of_another_shape_refuses_the_open() {
        let (home, db) = sqlite();
        drop(db);
        let other = super::TABLE_DDL.replace(
            "'made','supplied','local_ca'",
            "'made','supplied','local_ca','found'",
        );
        assert_ne!(other, super::TABLE_DDL);
        raw_db(home.path())
            .execute_batch(&format!("DROP TABLE web_tls_pair; {other};"))
            .unwrap();
        assert!(matches!(
            HostDb::open(home.path(), &NoSecrets),
            Err(Error::Outdated(object)) if object == "table web_tls_pair"
        ));
    }

    /// A missing object is a mismatch; a failed read (here: the file is locked) is an
    /// error, never advice to drop the object.
    #[test]
    fn an_unreadable_schema_is_an_error_not_a_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let reader = rusqlite::Connection::open(&path).unwrap();
        reader.execute_batch("CREATE TABLE other (x)").unwrap();
        reader.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert_eq!(
            super::super::first_mismatch(&reader, super::TABLE_DDL).unwrap(),
            Some("table web_tls_pair".to_string())
        );
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert!(super::super::first_mismatch(&reader, super::TABLE_DDL).is_err());
        assert!(matches!(
            super::super::require_schema(&reader, super::TABLE_DDL),
            Err(Error::Store(_))
        ));
    }
}
