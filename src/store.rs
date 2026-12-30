//! ============================================================================
//! Module:      crate::store
//! Purpose:     SQLite JSON document store, profile scoping, and unique IDs.
//! Details:     Persists typed application records in WAL-mode SQLite under
//!              `(kind, id)` primary keys with a 5-second busy timeout, isolating
//!              per-user bookies/ledger/to-do collections by active profile while
//!              sharing global odds snapshots, quota, and settings.
//! ============================================================================

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::{StartupResult, server::Result};

/// Identifier of the built-in default user profile (stored under unprefixed keys).
pub const DEFAULT_PROFILE_ID: &str = "default";
/// SQLite `records.kind` storing named user profile records.
pub const PROFILE_RECORD_KIND: &str = "profile";
/// SQLite `records.kind` storing global profile metadata (active profile pointer).
pub const PROFILE_META_KIND: &str = "profile-meta";
/// Record ID under `PROFILE_META_KIND` pointing to the currently active profile.
pub const ACTIVE_PROFILE_KEY: &str = "active";

/// SQLite `records.kind` collections isolated per named user profile.
/// Global collections (`odds`, `daily-odds`, `quota`, `smarkets_link`, `settings`,
/// `commission`, `maintenance`, `profile`, `profile-meta`) are shared across users.
const PROFILE_SCOPED_KINDS: &[&str] = &[
    "book",
    "book-balance",
    "book-welcome",
    "book-daily-offer",
    "daily-offer-log",
    "exchange-balance",
    "deposit-entry",
    "task",
    "club",
    "club-run",
    "offer",
    "bet",
    "ledger",
    "gmail-offer",
    "imported-task",
    "task-request",
    "external_freebet_req",
];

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

/// Generates a safe, bounded identifier for a newly created named user profile (`p_<12 hex>`).
pub fn new_profile_id() -> String {
    format!("p_{}", &id()[..12])
}

/// Validates that `profile_id` is either `"default"` or a generated `p_<12 lowercase hex>` ID.
pub fn is_valid_profile_id(profile_id: &str) -> bool {
    profile_id == DEFAULT_PROFILE_ID
        || (profile_id.len() == 14
            && profile_id.starts_with("p_")
            && profile_id[2..]
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// Returns `true` when `kind` is isolated per user profile rather than shared globally.
pub fn is_profile_scoped(kind: &str) -> bool {
    PROFILE_SCOPED_KINDS.contains(&kind)
}

/// Maps a logical collection `kind` to its physical SQLite `records.kind` key for `profile_id`.
/// The default profile uses unprefixed keys for full backwards compatibility.
pub fn scoped_kind_for(profile_id: &str, kind: &str) -> String {
    if !is_profile_scoped(kind) || profile_id == DEFAULT_PROFILE_ID {
        kind.to_owned()
    } else {
        format!("u:{profile_id}:{kind}")
    }
}

/// Reads the currently active profile ID from SQLite, defaulting to `"default"`.
pub fn active_profile_id(db: &Connection) -> Result<String> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM records WHERE kind=?1 AND id=?2",
            params![PROFILE_META_KIND, ACTIVE_PROFILE_KEY],
            |row| row.get(0),
        )
        .optional()?;
    match raw.as_deref() {
        Some(json) => {
            let parsed: String = serde_json::from_str(json)?;
            if is_valid_profile_id(&parsed) {
                Ok(parsed)
            } else {
                Ok(DEFAULT_PROFILE_ID.to_owned())
            }
        }
        None => Ok(DEFAULT_PROFILE_ID.to_owned()),
    }
}

/// Resolves the physical SQLite `records.kind` key for the currently active profile.
pub fn scoped_kind(db: &Connection, kind: &str) -> Result<String> {
    if !is_profile_scoped(kind) {
        return Ok(kind.to_owned());
    }
    let profile = active_profile_id(db)?;
    Ok(scoped_kind_for(&profile, kind))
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

/// Reads and deserialises a single record by `(kind, id)` in the active profile.
pub fn get<T: DeserializeOwned>(db: &Connection, kind: &str, id: &str) -> Result<Option<T>> {
    let storage_kind = scoped_kind(db, kind)?;
    get_raw(db, &storage_kind, id)
}

/// Reads and deserialises a single record for an explicit `profile_id`.
pub fn get_for<T: DeserializeOwned>(
    db: &Connection,
    profile_id: &str,
    kind: &str,
    id: &str,
) -> Result<Option<T>> {
    let storage_kind = scoped_kind_for(profile_id, kind);
    get_raw(db, &storage_kind, id)
}

fn get_raw<T: DeserializeOwned>(
    db: &Connection,
    storage_kind: &str,
    id: &str,
) -> Result<Option<T>> {
    let json: Option<String> = db
        .query_row(
            "SELECT value FROM records WHERE kind=?1 AND id=?2",
            params![storage_kind, id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.as_deref().map(serde_json::from_str).transpose()?)
}

/// Serialises and upserts a single record under `(kind, id)` in the active profile.
pub fn put<T: Serialize>(db: &Connection, kind: &str, id: &str, value: &T) -> Result<()> {
    let storage_kind = scoped_kind(db, kind)?;
    put_raw(db, &storage_kind, id, value)
}

/// Serialises and upserts a single record for an explicit `profile_id`.
pub fn put_for<T: Serialize>(
    db: &Connection,
    profile_id: &str,
    kind: &str,
    id: &str,
    value: &T,
) -> Result<()> {
    let storage_kind = scoped_kind_for(profile_id, kind);
    put_raw(db, &storage_kind, id, value)
}

fn put_raw<T: Serialize>(
    db: &Connection,
    storage_kind: &str,
    id: &str,
    value: &T,
) -> Result<()> {
    db.execute(
        "INSERT INTO records VALUES (?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET value=excluded.value",
        params![storage_kind, id, serde_json::to_string(value)?],
    )?;
    Ok(())
}

/// Lists and deserialises all records belonging to `kind` in the active profile, ordered by `id`.
pub fn list<T: DeserializeOwned>(db: &Connection, kind: &str) -> Result<Vec<Row<T>>> {
    let storage_kind = scoped_kind(db, kind)?;
    list_raw(db, &storage_kind)
}

/// Lists and deserialises all records belonging to `kind` for an explicit `profile_id`.
pub fn list_for<T: DeserializeOwned>(
    db: &Connection,
    profile_id: &str,
    kind: &str,
) -> Result<Vec<Row<T>>> {
    let storage_kind = scoped_kind_for(profile_id, kind);
    list_raw(db, &storage_kind)
}

fn list_raw<T: DeserializeOwned>(db: &Connection, storage_kind: &str) -> Result<Vec<Row<T>>> {
    let mut statement = db.prepare("SELECT id,value FROM records WHERE kind=?1 ORDER BY id")?;
    let records =
        statement.query_map([storage_kind], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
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

/// Deletes the record identified by `(kind, id)` in the active profile if present.
pub fn remove(db: &Connection, kind: &str, id: &str) -> Result<()> {
    let storage_kind = scoped_kind(db, kind)?;
    db.execute(
        "DELETE FROM records WHERE kind=?1 AND id=?2",
        params![storage_kind, id],
    )?;
    Ok(())
}

/// Deletes all scoped records and compacted bet markers belonging to a non-default profile.
pub fn delete_all_for_profile(db: &Connection, profile_id: &str) -> Result<()> {
    if profile_id == DEFAULT_PROFILE_ID || !is_valid_profile_id(profile_id) {
        return Ok(());
    }
    let start = format!("u:{profile_id}:");
    // ';' (0x3B) immediately follows ':' (0x3A) in ASCII, giving an exact prefix range scan.
    let end = format!("u:{profile_id};");
    db.execute(
        "DELETE FROM records WHERE kind >= ?1 AND kind < ?2",
        params![start, end],
    )?;
    db.execute(
        "DELETE FROM compacted_bets WHERE id >= ?1 AND id < ?2",
        params![start, end],
    )?;
    Ok(())
}

fn compacted_bet_key(db: &Connection, bet_id: &str) -> Result<String> {
    let profile = active_profile_id(db)?;
    if profile == DEFAULT_PROFILE_ID {
        Ok(bet_id.to_owned())
    } else {
        Ok(format!("u:{profile}:{bet_id}"))
    }
}

/// Checks whether `bet_id` has been compacted in the active profile.
pub fn has_compacted_bet(db: &Connection, bet_id: &str) -> Result<bool> {
    let key = compacted_bet_key(db, bet_id)?;
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM compacted_bets WHERE id=?1)",
        [key],
        |row| row.get(0),
    )?;
    Ok(exists)
}

/// Records `bet_id` as compacted for the active profile.
pub fn insert_compacted_bet(db: &Connection, bet_id: &str) -> Result<()> {
    let key = compacted_bet_key(db, bet_id)?;
    db.execute("INSERT OR IGNORE INTO compacted_bets (id) VALUES (?1)", [key])?;
    Ok(())
}

/// Lists all compacted bet IDs belonging to the active profile (with any profile prefix stripped).
pub fn list_compacted_bets(db: &Connection) -> Result<Vec<String>> {
    let profile = active_profile_id(db)?;
    let mut ids = Vec::new();
    if profile == DEFAULT_PROFILE_ID {
        let mut stmt =
            db.prepare("SELECT id FROM compacted_bets WHERE id < 'u:' OR id >= 'u;' ORDER BY id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for item in rows {
            ids.push(item?);
        }
    } else {
        let start = format!("u:{profile}:");
        let end = format!("u:{profile};");
        let mut stmt = db.prepare(
            "SELECT id FROM compacted_bets WHERE id >= ?1 AND id < ?2 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![&start, &end], |row| row.get::<_, String>(0))?;
        for item in rows {
            let full = item?;
            if let Some(stripped) = full.strip_prefix(&start) {
                ids.push(stripped.to_owned());
            }
        }
    }
    Ok(ids)
}

/// Clears all compacted bet markers belonging to the active profile only.
pub fn clear_compacted_bets(db: &Connection) -> Result<()> {
    let profile = active_profile_id(db)?;
    if profile == DEFAULT_PROFILE_ID {
        db.execute(
            "DELETE FROM compacted_bets WHERE id < 'u:' OR id >= 'u;'",
            [],
        )?;
    } else {
        let start = format!("u:{profile}:");
        let end = format!("u:{profile};");
        db.execute(
            "DELETE FROM compacted_bets WHERE id >= ?1 AND id < ?2",
            params![start, end],
        )?;
    }
    Ok(())
}
