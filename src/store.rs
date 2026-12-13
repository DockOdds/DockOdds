//! ============================================================================
//! Module:      crate::store
//! Purpose:     SQLite JSON document store and unique ID generator.
//! Details:     Persists typed application records in WAL-mode SQLite under
//!              `(kind, id)` primary keys with a 5-second busy timeout.
//! ============================================================================

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::{StartupResult, server::Result};

#[derive(Clone)]
pub struct Store(PathBuf);

#[derive(Serialize)]
pub struct Row<T> {
    pub id: String,
    pub value: T,
}

/// Generates a random 128-bit lowercase hexadecimal record identifier.
pub fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Store {
    /// Creates or opens `matchedbetter.sqlite` inside `directory` and runs schema DDL.
    ///
    /// Parameters:
    /// - `directory`: Writable data directory path.
    ///
    /// Returns:
    /// - `Ok(Store)` ready for queries and transactions, or an I/O / SQLite error.
    pub fn new(directory: &Path) -> StartupResult<Self> {
        std::fs::create_dir_all(directory)?;
        let store = Self(directory.join("matchedbetter.sqlite"));
        store.open()?.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS records (
                 kind TEXT NOT NULL,
                 id TEXT NOT NULL,
                 value TEXT NOT NULL,
                 PRIMARY KEY (kind, id)
             );
             CREATE TABLE IF NOT EXISTS compacted_bets (id TEXT PRIMARY KEY) WITHOUT ROWID;",
        )?;
        Ok(store)
    }

    /// Opens a SQLite connection configured with a 5-second busy timeout.
    pub fn open(&self) -> rusqlite::Result<Connection> {
        let db = Connection::open(&self.0)?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(db)
    }
}

/// Reads and deserialises a single record by `(kind, id)`, returning `None` if absent.
pub fn get<T: DeserializeOwned>(db: &Connection, kind: &str, id: &str) -> Result<Option<T>> {
    let json: Option<String> = db
        .query_row(
            "SELECT value FROM records WHERE kind=?1 AND id=?2",
            params![kind, id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.as_deref().map(serde_json::from_str).transpose()?)
}

/// Serialises and upserts a single record under `(kind, id)`.
pub fn put<T: Serialize>(db: &Connection, kind: &str, id: &str, value: &T) -> Result<()> {
    db.execute(
        "INSERT INTO records VALUES (?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET value=excluded.value",
        params![kind, id, serde_json::to_string(value)?],
    )?;
    Ok(())
}

/// Lists and deserialises all records belonging to `kind`, ordered by `id`.
pub fn list<T: DeserializeOwned>(db: &Connection, kind: &str) -> Result<Vec<Row<T>>> {
    let mut statement = db.prepare("SELECT id,value FROM records WHERE kind=?1 ORDER BY id")?;
    let records = statement.query_map([kind], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    records
        .map(|record| {
            let (id, json) = record?;
            Ok(Row {
                id,
                value: serde_json::from_str(&json)?,
            })
        })
        .collect()
}

/// Deletes the record identified by `(kind, id)` if present.
pub fn remove(db: &Connection, kind: &str, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM records WHERE kind=?1 AND id=?2",
        params![kind, id],
    )?;
    Ok(())
}
