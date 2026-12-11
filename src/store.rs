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

pub fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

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
             CREATE TABLE IF NOT EXISTS compacted_bets (id TEXT PRIMARY KEY) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS calculations (
                 id TEXT PRIMARY KEY,
                 calculated_at TEXT NOT NULL,
                 mode TEXT NOT NULL,
                 stake REAL NOT NULL,
                 back REAL NOT NULL,
                 lay REAL NOT NULL,
                 commission REAL NOT NULL,
                 stake_returned INTEGER NOT NULL,
                 lay_stake REAL NOT NULL,
                 liability REAL NOT NULL,
                 cash REAL NOT NULL,
                 win_pence INTEGER NOT NULL,
                 lose_pence INTEGER NOT NULL,
                 expected_pence INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_calculations_at ON calculations(calculated_at);
             CREATE TABLE IF NOT EXISTS calculation_summaries (
                 day TEXT PRIMARY KEY,
                 count INTEGER NOT NULL,
                 total_stake_pence INTEGER NOT NULL,
                 total_expected_pence INTEGER NOT NULL,
                 best_expected_pence INTEGER NOT NULL,
                 worst_expected_pence INTEGER NOT NULL
             );",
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

pub fn remove(db: &Connection, kind: &str, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM records WHERE kind=?1 AND id=?2",
        params![kind, id],
    )?;
    Ok(())
}
