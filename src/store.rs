use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::Connection;

use crate::StartupResult;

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
