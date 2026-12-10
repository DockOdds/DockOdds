use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::{StartupResult, server::Result};

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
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

    pub fn open(&self) -> rusqlite::Result<Connection> {
        let db = Connection::open(&self.0)?;
        db.busy_timeout(Duration::from_secs(5))?;
        Ok(db)
    }
}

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

pub fn put<T: Serialize>(db: &Connection, kind: &str, id: &str, value: &T) -> Result<()> {
    db.execute(
        "INSERT INTO records VALUES (?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET value=excluded.value",
        params![kind, id, serde_json::to_string(value)?],
    )?;
    Ok(())
}
