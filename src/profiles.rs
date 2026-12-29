//! ============================================================================
//! Module:      crate::profiles
//! Purpose:     Named multi-user profile management on the shared SQLite store.
//! Details:     Allows creating, naming, renaming, switching, and deleting user
//!              profiles with isolated bookies lists, balances, offers, to-dos,
//!              and bet logs while sharing cached odds, API quota, and settings.
//! ============================================================================

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books::{Book, Status, WelcomeOffer},
    daily_offers::DailyOffer,
    server::{App, Error, Result, Shared},
    store::{
        self, ACTIVE_PROFILE_KEY, DEFAULT_PROFILE_ID, PROFILE_META_KIND, PROFILE_RECORD_KIND,
    },
};

/// Maximum number of named user profiles permitted in one workspace (including default).
const MAX_PROFILES: usize = 20;
/// Maximum UTF-8 byte length permitted for a user profile display name.
const MAX_PROFILE_NAME_BYTES: usize = 48;
/// Fallback display name for the default user profile when not explicitly named.
const DEFAULT_PROFILE_NAME: &str = "Default";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProfileRecord {
    pub name: String,
    pub created_at: DateTime<Utc>,
}

/// How to populate a newly created user profile's bookies list.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BookSeedMode {
    /// Copies bookmaker entries and welcome offer templates with statuses reset to Prospective.
    #[default]
    FreshProspective,
    /// Clones the current user's bookies list (statuses, links, welcome and daily templates).
    CopyCurrent,
    /// Starts with an empty bookies list.
    Empty,
}

#[derive(Debug, Deserialize)]
pub struct CreateProfileInput {
    pub name: String,
    #[serde(default)]
    pub book_seed: BookSeedMode,
    #[serde(default = "default_switch_to")]
    pub switch_to: bool,
}

fn default_switch_to() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct RenameProfileInput {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct SelectProfileInput {
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub active: bool,
    pub book_count: usize,
    pub good_count: usize,
}

#[derive(Debug, Serialize)]
pub struct ProfileBoard {
    pub active_id: String,
    pub active_name: String,
    pub items: Vec<ProfileSummary>,
}

/// Normalises and validates a user profile name (1–48 bytes, no control characters).
pub fn normalise_name(raw: &str) -> Result<String> {
    if raw.chars().any(char::is_control) {
        return Err(Error::bad(
            "Enter a user name between 1 and 48 characters.",
        ));
    }
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || cleaned.len() > MAX_PROFILE_NAME_BYTES {
        return Err(Error::bad(
            "Enter a user name between 1 and 48 characters.",
        ));
    }
    Ok(cleaned)
}

fn default_profile_name(app: &App, db: &Connection) -> Result<String> {
    if let Some(saved) = store::get::<ProfileRecord>(db, PROFILE_RECORD_KIND, DEFAULT_PROFILE_ID)?
        && let Ok(clean) = normalise_name(&saved.name)
    {
        return Ok(clean);
    }
    if let Ok(Some(username)) = app.secrets.get("app-username")
        && let Ok(clean) = normalise_name(&username)
    {
        return Ok(clean);
    }
    Ok(DEFAULT_PROFILE_NAME.to_owned())
}

fn count_books(db: &Connection, profile_id: &str) -> Result<(usize, usize)> {
    let books = store::list_for::<Book>(db, profile_id, "book")?;
    let total = books.len();
    let good = books
        .iter()
        .filter(|row| row.value.status == Status::Known)
        .count();
    Ok((total, good))
}

/// Builds the full profile board listing the default profile first, followed by named users.
pub fn board(app: &App, db: &Connection) -> Result<ProfileBoard> {
    let stored_active = store::active_profile_id(db)?;
    let mut rows = store::list::<ProfileRecord>(db, PROFILE_RECORD_KIND)?;
    let mut extra: Vec<(String, ProfileRecord)> = rows
        .drain(..)
        .filter(|row| row.id != DEFAULT_PROFILE_ID && store::is_valid_profile_id(&row.id))
        .map(|row| (row.id, row.value))
        .collect();
    extra.sort_by(|(id_a, a), (id_b, b)| a.created_at.cmp(&b.created_at).then(id_a.cmp(id_b)));

    let active_id = if stored_active == DEFAULT_PROFILE_ID
        || extra.iter().any(|(id, _)| id == &stored_active)
    {
        stored_active
    } else {
        DEFAULT_PROFILE_ID.to_owned()
    };

    let default_name = default_profile_name(app, db)?;
    let (default_total, default_good) = count_books(db, DEFAULT_PROFILE_ID)?;
    let mut items = Vec::with_capacity(extra.len().saturating_add(1));
    items.push(ProfileSummary {
        id: DEFAULT_PROFILE_ID.to_owned(),
        name: default_name.clone(),
        is_default: true,
        active: active_id == DEFAULT_PROFILE_ID,
        book_count: default_total,
        good_count: default_good,
    });

    let mut active_name = default_name;
    for (id, record) in extra {
        let is_active = id == active_id;
        if is_active {
            active_name = record.name.clone();
        }
        let (book_count, good_count) = count_books(db, &id)?;
        items.push(ProfileSummary {
            id,
            name: record.name,
            is_default: false,
            active: is_active,
            book_count,
            good_count,
        });
    }

    Ok(ProfileBoard {
        active_id,
        active_name,
        items,
    })
}

fn ensure_unique_name(
    app: &App,
    db: &Connection,
    candidate: &str,
    ignore_id: Option<&str>,
) -> Result<()> {
    let target = candidate.to_lowercase();
    if ignore_id != Some(DEFAULT_PROFILE_ID)
        && default_profile_name(app, db)?.to_lowercase() == target
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Another user profile already uses that name.",
        ));
    }
    for row in store::list::<ProfileRecord>(db, PROFILE_RECORD_KIND)? {
        if row.id == DEFAULT_PROFILE_ID || ignore_id == Some(row.id.as_str()) {
            continue;
        }
        if row.value.name.to_lowercase() == target {
            return Err(Error(
                StatusCode::CONFLICT,
                "Another user profile already uses that name.",
            ));
        }
    }
    Ok(())
}

fn seed_books_for_profile(
    tx: &Connection,
    target_profile: &str,
    source_profile: &str,
    mode: BookSeedMode,
) -> Result<()> {
    if mode == BookSeedMode::Empty {
        return Ok(());
    }
    let mut source_books = store::list_for::<Book>(tx, source_profile, "book")?;
    let effective_source = if source_books.is_empty() && source_profile != DEFAULT_PROFILE_ID {
        source_books = store::list_for::<Book>(tx, DEFAULT_PROFILE_ID, "book")?;
        DEFAULT_PROFILE_ID
    } else {
        source_profile
    };
    for mut row in source_books {
        if mode == BookSeedMode::FreshProspective {
            row.value.status = Status::Prospect;
        }
        store::put_for(tx, target_profile, "book", &row.id, &row.value)?;
    }
    for mut row in store::list_for::<WelcomeOffer>(tx, effective_source, "book-welcome")? {
        if mode == BookSeedMode::FreshProspective {
            row.value.completed = false;
        }
        store::put_for(tx, target_profile, "book-welcome", &row.id, &row.value)?;
    }
    if mode == BookSeedMode::CopyCurrent {
        for row in store::list_for::<DailyOffer>(tx, effective_source, "book-daily-offer")? {
            store::put_for(tx, target_profile, "book-daily-offer", &row.id, &row.value)?;
        }
    }
    Ok(())
}

/// HTTP handler for `GET /api/profiles`; returns all named user profiles and the active selection.
pub async fn list(State(app): State<Shared>) -> Result<Json<ProfileBoard>> {
    let db = app.store.open()?;
    Ok(Json(board(&app, &db)?))
}

/// HTTP handler for `POST /api/profiles`; creates a named user profile with its own bookies list.
pub async fn create(
    State(app): State<Shared>,
    Json(input): Json<CreateProfileInput>,
) -> Result<(StatusCode, Json<ProfileBoard>)> {
    let name = normalise_name(&input.name)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let existing_extras = store::list::<ProfileRecord>(&tx, PROFILE_RECORD_KIND)?
        .into_iter()
        .filter(|row| row.id != DEFAULT_PROFILE_ID)
        .count();
    if existing_extras.saturating_add(1) >= MAX_PROFILES {
        return Err(Error::bad("You can keep up to 20 user profiles."));
    }
    ensure_unique_name(&app, &tx, &name, None)?;

    let source_profile = store::active_profile_id(&tx)?;
    let new_id = store::new_profile_id();
    let record = ProfileRecord {
        name,
        created_at: Utc::now(),
    };
    store::put(&tx, PROFILE_RECORD_KIND, &new_id, &record)?;
    seed_books_for_profile(&tx, &new_id, &source_profile, input.book_seed)?;

    if input.switch_to {
        store::put(&tx, PROFILE_META_KIND, ACTIVE_PROFILE_KEY, &new_id)?;
    }
    tx.commit()?;
    Ok((StatusCode::CREATED, Json(board(&app, &db)?)))
}

/// HTTP handler for `POST /api/profiles/select`; switches the active user profile.
pub async fn select(
    State(app): State<Shared>,
    Json(input): Json<SelectProfileInput>,
) -> Result<Json<ProfileBoard>> {
    let target = input.id.trim().to_owned();
    if !store::is_valid_profile_id(&target) {
        return Err(Error::bad("Choose a valid user profile."));
    }
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if target != DEFAULT_PROFILE_ID
        && store::get::<ProfileRecord>(&tx, PROFILE_RECORD_KIND, &target)?.is_none()
    {
        return Err(Error(StatusCode::NOT_FOUND, "User profile not found."));
    }
    store::put(&tx, PROFILE_META_KIND, ACTIVE_PROFILE_KEY, &target)?;
    tx.commit()?;
    Ok(Json(board(&app, &db)?))
}

/// HTTP handler for `PUT /api/profiles/{id}`; renames any user profile (including the default user).
pub async fn rename(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<RenameProfileInput>,
) -> Result<Json<ProfileBoard>> {
    if !store::is_valid_profile_id(&id) {
        return Err(Error::bad("Choose a valid user profile."));
    }
    let name = normalise_name(&input.name)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing = store::get::<ProfileRecord>(&tx, PROFILE_RECORD_KIND, &id)?;
    if id != DEFAULT_PROFILE_ID && existing.is_none() {
        return Err(Error(StatusCode::NOT_FOUND, "User profile not found."));
    }
    ensure_unique_name(&app, &tx, &name, Some(&id))?;
    let record = ProfileRecord {
        name,
        created_at: existing.map_or_else(Utc::now, |saved| saved.created_at),
    };
    store::put(&tx, PROFILE_RECORD_KIND, &id, &record)?;
    tx.commit()?;
    Ok(Json(board(&app, &db)?))
}

/// HTTP handler for `DELETE /api/profiles/{id}`; removes a non-default profile and its isolated data.
pub async fn remove(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<ProfileBoard>> {
    if id == DEFAULT_PROFILE_ID {
        return Err(Error::bad("The default user profile cannot be deleted."));
    }
    if !store::is_valid_profile_id(&id) {
        return Err(Error::bad("Choose a valid user profile."));
    }
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if store::get::<ProfileRecord>(&tx, PROFILE_RECORD_KIND, &id)?.is_none() {
        return Err(Error(StatusCode::NOT_FOUND, "User profile not found."));
    }
    store::delete_all_for_profile(&tx, &id)?;
    store::remove(&tx, PROFILE_RECORD_KIND, &id)?;
    if store::active_profile_id(&tx)? == id {
        store::put(
            &tx,
            PROFILE_META_KIND,
            ACTIVE_PROFILE_KEY,
            &DEFAULT_PROFILE_ID,
        )?;
    }
    tx.commit()?;
    Ok(Json(board(&app, &db)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_profile_names_and_generated_ids() {
        assert_eq!(normalise_name("  Partner  Two ").unwrap(), "Partner Two");
        assert!(normalise_name("   ").is_err());
        assert!(normalise_name("Bad\nName").is_err());
        assert!(normalise_name(&"a".repeat(MAX_PROFILE_NAME_BYTES + 1)).is_err());
        assert!(store::is_valid_profile_id(DEFAULT_PROFILE_ID));
        let generated = store::new_profile_id();
        assert!(store::is_valid_profile_id(&generated));
        assert!(!store::is_valid_profile_id("../etc"));
        assert!(!store::is_valid_profile_id("p_UPPERCASE123"));
        assert!(!store::is_valid_profile_id("u:p_0123456789ab:book"));
    }

    #[test]
    fn isolates_profile_scoped_kinds_and_shares_global_kinds() {
        assert!(store::is_profile_scoped("book"));
        assert!(store::is_profile_scoped("book-balance"));
        assert!(store::is_profile_scoped("task"));
        assert!(store::is_profile_scoped("bet"));
        assert!(!store::is_profile_scoped("odds"));
        assert!(!store::is_profile_scoped("daily-odds"));
        assert!(!store::is_profile_scoped("quota"));
        assert!(!store::is_profile_scoped("settings"));
        assert!(!store::is_profile_scoped("profile"));
        assert_eq!(store::scoped_kind_for("default", "book"), "book");
        assert_eq!(
            store::scoped_kind_for("p_0123456789ab", "book"),
            "u:p_0123456789ab:book"
        );
        assert_eq!(store::scoped_kind_for("p_0123456789ab", "odds"), "odds");
    }
}
