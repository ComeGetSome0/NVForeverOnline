//! An online server's database (private fork, docs/design/online-server.md §16, phase
//! P7): one SQLite file in the server's home, reached only through [`Store`].
//!
//! - **Opened** with write-ahead logging and `synchronous = NORMAL` (a commit survives the
//!   process being killed; a power cut may lose the last commits, never corrupt the file)
//!   [documented: sqlite.org "Write-Ahead Logging", "PRAGMA synchronous"].
//! - **Schema** by version (`PRAGMA user_version`), each step applied once in a
//!   transaction ([`MIGRATIONS`]); a file of a newer version than this build knows is
//!   refused rather than changed.
//! - **Characters** ([`Store::save_character`], [`Store::load_character`]): one row per
//!   character, by name (case-insensitive), its state as the engine's own bytes (the
//!   co-op player record, compressed) [design: §16.2's columns come with accounts, A1, and
//!   with the server's own inventories; the blob is the character until then].
//! - **Audit** ([`Store::audit`]): an append-only log of what happened, for support.
//!
//! No game data is kept: FormIDs and what players did (§16.4).

use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub use rusqlite::Error;

/// The schema, one step per version: step `i` takes the file from version `i` to `i + 1`.
pub const MIGRATIONS: &[&str] = &["
    CREATE TABLE characters (
        name     TEXT PRIMARY KEY COLLATE NOCASE,
        state    BLOB NOT NULL,
        created  INTEGER NOT NULL,
        updated  INTEGER NOT NULL
    );
    CREATE TABLE audit (
        id      INTEGER PRIMARY KEY,
        at      INTEGER NOT NULL,
        kind    TEXT NOT NULL,
        who     TEXT NOT NULL,
        detail  TEXT NOT NULL
    );
"];

/// Seconds since 1970 (UTC).
fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// An online server's database (module notes).
pub struct Store {
    db: Connection,
}

impl Store {
    /// Open (or make) the database at `path` and bring its schema up to date.
    pub fn open(path: &Path) -> Result<Store, Error> {
        Self::with(Connection::open(path)?)
    }

    /// A database in memory, for tests.
    pub fn in_memory() -> Result<Store, Error> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(mut db: Connection) -> Result<Store, Error> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version as usize > MIGRATIONS.len() {
            return Err(Error::InvalidParameterName(format!("the database is of schema version {version}, newer than this build's {}", MIGRATIONS.len())));
        }
        for (i, step) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = db.transaction()?;
            tx.execute_batch(step)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Store { db })
    }

    /// The schema version of the open file.
    pub fn version(&self) -> Result<i64, Error> {
        self.db.pragma_query_value(None, "user_version", |r| r.get(0))
    }

    /// Keep character `name`'s state (a new row, or the row replaced), in one transaction.
    pub fn save_character(&mut self, name: &str, state: &[u8]) -> Result<(), Error> {
        let t = now();
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO characters (name, state, created, updated) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(name) DO UPDATE SET state = excluded.state, updated = excluded.updated",
            params![name, state, t],
        )?;
        tx.commit()
    }

    /// Character `name`'s state, if one is kept.
    pub fn load_character(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        self.db.query_row("SELECT state FROM characters WHERE name = ?1", params![name], |r| r.get(0)).optional()
    }

    /// The names of the characters kept, by name.
    pub fn characters(&self) -> Result<Vec<String>, Error> {
        let mut st = self.db.prepare("SELECT name FROM characters ORDER BY name COLLATE NOCASE")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// Append to the audit log.
    pub fn audit(&mut self, kind: &str, who: &str, detail: &str) -> Result<(), Error> {
        self.db.execute("INSERT INTO audit (at, kind, who, detail) VALUES (?1, ?2, ?3, ?4)", params![now(), kind, who, detail])?;
        Ok(())
    }

    /// The last `n` audit entries, newest first: (kind, who, detail).
    pub fn recent_audit(&self, n: usize) -> Result<Vec<(String, String, String)>, Error> {
        let mut st = self.db.prepare("SELECT kind, who, detail FROM audit ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map(params![n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_is_kept_by_name_ignoring_case_and_replaced() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(s.load_character("Courier").unwrap(), None);
        s.save_character("Courier", b"one").unwrap();
        assert_eq!(s.load_character("courier").unwrap().as_deref(), Some(&b"one"[..]));
        s.save_character("COURIER", b"two").unwrap();
        assert_eq!(s.load_character("Courier").unwrap().as_deref(), Some(&b"two"[..]));
        assert_eq!(s.characters().unwrap(), vec!["Courier".to_string()]);
    }

    #[test]
    fn a_file_survives_reopening_and_keeps_its_schema() {
        let dir = std::env::temp_dir().join(format!("nvf-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.sqlite3");
        let _ = std::fs::remove_file(&path);
        {
            let mut s = Store::open(&path).unwrap();
            s.save_character("Benny", b"checkered").unwrap();
            s.audit("join", "Benny", "from 127.0.0.1").unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.load_character("benny").unwrap().as_deref(), Some(&b"checkered"[..]));
        assert_eq!(s.recent_audit(5).unwrap(), vec![("join".to_string(), "Benny".to_string(), "from 127.0.0.1".to_string())]);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_schema_is_refused_not_changed() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        assert!(Store::with(db).is_err());
    }
}
