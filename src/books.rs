//! ============================================================================
//! Module:      crate::books
//! Purpose:     Bookmaker catalog, account curation, and sister-firm links.
//! Details:     Manages user-added bookmakers across Good, Prospective, and Gubbed,
//!              propagates gubbed blocks across linked sister firms when enabled,
//!              and prevents cyclic `related_to` price-mapping chains.
//! ============================================================================

use std::collections::{BTreeMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    calculator::{Mode, pence},
    secrets::Secrets,
    server::{Error, Result, Shared},
    settings::{self, valid_stake},
    store::{self, Row},
    tasks::{self, Filters, Format, Plan, Task},
};


#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Known,
    Prospect,
    Blocked,
    Placeholder,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Book {
    pub name: String,
    #[serde(default)]
    pub feed: String,
    pub status: Status,
    #[serde(default)]
    pub related_to: Option<String>,
    #[serde(flatten)]
    pub(crate) details: BTreeMap<String, Value>,
}

#[derive(Serialize)]
pub struct Summary {
    pub name: String,
    pub feed: String,
    pub related_to: Option<String>,
    pub saved_category: Category,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Good,
    Gubbed,
    Prospective,
}

impl From<&Status> for Category {
    fn from(status: &Status) -> Self {
        match status {
            Status::Known => Self::Good,
            Status::Blocked => Self::Gubbed,
            Status::Prospect | Status::Placeholder => Self::Prospective,
        }
    }
}

/// Maximum cash or free-bet balance accepted for a bookmaker account (£10,000,000).
const MAX_BALANCE_POUNDS: f64 = 10_000_000.0;

/// Recorded balance snapshot for a bookmaker account.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AccountBalance {
    pub balance_pence: i64,
    #[serde(default)]
    pub free_bet_pence: Option<i64>,
    #[serde(default)]
    pub note: String,
    pub updated_at: DateTime<Utc>,
}

/// Private bookmaker login credentials stored exclusively in `secrets.sqlite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct BookCredentials {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Deserialize)]
pub struct BalanceInput {
    pub balance: f64,
    #[serde(default)]
    pub free_bet_balance: Option<f64>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct CredentialsInput {
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub notes: String,
}

/// Structured sign-up / welcome offer attached to a prospective or active bookmaker.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WelcomeOffer {
    pub title: String,
    #[serde(default)]
    pub qualifying_count: u8,
    #[serde(default)]
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub qualifying_min_odds: Option<f64>,
    #[serde(default)]
    pub free_count: u8,
    #[serde(default)]
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub stake_returned: bool,
    #[serde(default)]
    pub terms: String,
    #[serde(default)]
    pub completed: bool,
}

#[derive(Serialize)]
pub struct DirectoryEntry {
    #[serde(flatten)]
    summary: Summary,
    category: Category,
    balance: Option<f64>,
    free_bet_balance: Option<f64>,
    balance_updated_at: Option<DateTime<Utc>>,
    has_credentials: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    welcome_offer: Option<WelcomeOffer>,
}

/// Loads all saved bookmaker welcome offers keyed by bookmaker ID.
pub fn all_welcome_offers(db: &Connection) -> Result<BTreeMap<String, WelcomeOffer>> {
    let rows = store::list::<WelcomeOffer>(db, "book-welcome")?;
    Ok(rows.into_iter().map(|row| (row.id, row.value)).collect())
}

/// HTTP handler for `PUT /api/books/{id}/welcome-offer`; saves or updates a bookmaker's welcome offer.
pub async fn put_welcome_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(mut input): Json<WelcomeOffer>,
) -> Result<Json<WelcomeOffer>> {
    input.title = input.title.trim().to_owned();
    input.terms = input.terms.trim().to_owned();
    if input.title.is_empty() || input.title.len() > 200 || input.terms.len() > 2_000 {
        return Err(Error::bad("Enter a welcome offer title (1–200 chars) and keep terms within 2,000 bytes."));
    }
    if input.qualifying_count > 10 || input.free_count > 10 {
        return Err(Error::bad("Use up to 10 qualifying and 10 free bets per welcome offer."));
    }
    if input.qualifying_stake.is_some_and(|s| !valid_stake(s))
        || input.free_stake.is_some_and(|s| !valid_stake(s))
    {
        return Err(Error::bad("Enter positive stakes up to £10,000."));
    }
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::get::<Book>(&tx, "book", &id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    store::put(&tx, "book-welcome", &id, &input)?;
    tx.commit()?;
    Ok(Json(input))
}

/// HTTP handler for `DELETE /api/books/{id}/welcome-offer`; removes a bookmaker's saved welcome offer.
pub async fn delete_welcome_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    store::remove(&app.store.open()?, "book-welcome", &id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `POST /api/books/{id}/welcome-offer/start`; creates linked qualifying + free-bet To-dos for the welcome offer.
pub async fn start_welcome_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>)> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut book = active(&tx, &id)?;
    let mut welcome: WelcomeOffer = store::get(&tx, "book-welcome", &id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "No welcome offer is saved for this bookmaker.",
    ))?;
    // Promote a Prospective bookie to Good when starting its welcome offer so Odds Search can match it immediately.
    if book.status == Status::Prospect {
        book.status = Status::Known;
        store::put(&tx, "book", &id, &book)?;
    }
    let q_count = welcome.qualifying_count;
    let f_count = welcome.free_count;
    let total = u16::from(q_count) + u16::from(f_count);
    if total == 0 || total > 20 {
        return Err(Error::bad(
            "This welcome offer has no structured qualifying/free bet counts yet — add it manually in To-dos.",
        ));
    }
    let offer_group = format!("welcome-{id}-{}", &store::id()[..8]);
    let offer_label = format!("{} — {}", book.name, welcome.title);
    let mut created = 0usize;
    let qual_plan = Plan {
        filters: Filters {
            min_back: welcome.qualifying_min_odds.filter(|v| (1.01..=10_000.0).contains(v)),
            ..Filters::default()
        },
        free_stake_returned: false,
        ..Plan::default()
    };
    for i in 1..=q_count {
        let task = Task {
            book: id.clone(),
            title: tasks::batch_title(&offer_label, Mode::Qualifying, i, q_count, total),
            mode: Mode::Qualifying,
            stake: welcome.qualifying_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: welcome.terms.clone(),
            plan: qual_plan.clone(),
            club_id: None,
            offer_group: Some(offer_group.clone()),
            offer_label: Some(offer_label.clone()),
        };
        let task_id = store::id();
        store::put(&tx, "task", &task_id, &task)?;
        created += 1;
    }
    let free_plan = Plan {
        free_stake_returned: welcome.stake_returned,
        ..Plan::default()
    };
    for i in 1..=f_count {
        let task = Task {
            book: id.clone(),
            title: tasks::batch_title(&offer_label, Mode::Freebet, i, f_count, total),
            mode: Mode::Freebet,
            stake: welcome.free_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: welcome.terms.clone(),
            plan: free_plan.clone(),
            club_id: None,
            offer_group: Some(offer_group.clone()),
            offer_label: Some(offer_label.clone()),
        };
        let task_id = store::id();
        store::put(&tx, "task", &task_id, &task)?;
        created += 1;
    }
    welcome.completed = true;
    store::put(&tx, "book-welcome", &id, &welcome)?;
    tx.commit()?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "book": id,
            "offer_group": offer_group,
            "added": created,
        })),
    ))
}

fn credential_secret_key(book_id: &str) -> String {
    format!("book-cred:{book_id}")
}

/// Loads all saved bookmaker balances keyed by bookmaker ID.
pub fn all_balances(db: &Connection) -> Result<BTreeMap<String, AccountBalance>> {
    let rows = store::list::<AccountBalance>(db, "book-balance")?;
    Ok(rows.into_iter().map(|row| (row.id, row.value)).collect())
}

/// Reads the saved balance for a single bookmaker, if recorded.
pub fn read_balance(db: &Connection, book_id: &str) -> Result<Option<AccountBalance>> {
    store::get::<AccountBalance>(db, "book-balance", book_id)
}

/// Validates and stores a bookmaker's cash (and optional free-bet) balance in integer pence.
pub fn save_balance(
    db: &Connection,
    book_id: &str,
    input: &BalanceInput,
) -> Result<AccountBalance> {
    if !input.balance.is_finite() || !(0.0..=MAX_BALANCE_POUNDS).contains(&input.balance) {
        return Err(Error::bad(
            "Enter a balance between £0 and £10,000,000.",
        ));
    }
    let free_bet_pence = match input.free_bet_balance {
        Some(value) => {
            if !value.is_finite() || !(0.0..=MAX_BALANCE_POUNDS).contains(&value) {
                return Err(Error::bad(
                    "Enter a free bet balance between £0 and £10,000,000.",
                ));
            }
            Some(pence(value))
        }
        None => None,
    };
    let note = input.note.trim();
    if note.len() > 500 {
        return Err(Error::bad("Keep balance notes under 500 bytes."));
    }
    store::get::<Book>(db, "book", book_id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    let record = AccountBalance {
        balance_pence: pence(input.balance),
        free_bet_pence,
        note: note.to_owned(),
        updated_at: Utc::now(),
    };
    store::put(db, "book-balance", book_id, &record)?;
    Ok(record)
}

/// Reads private login credentials for `book_id` from `secrets.sqlite`.
pub fn read_credentials(secrets: &Secrets, book_id: &str) -> Result<Option<BookCredentials>> {
    let Some(raw) = secrets.get(&credential_secret_key(book_id))? else {
        return Ok(None);
    };
    let parsed: BookCredentials = serde_json::from_str(&raw)
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Stored bookmaker credentials are unreadable."))?;
    Ok(Some(parsed))
}

/// Validates and stores private login credentials for `book_id` inside `secrets.sqlite`.
pub fn store_credentials(
    secrets: &Secrets,
    book_id: &str,
    input: &CredentialsInput,
) -> Result<()> {
    let username = input.username.trim();
    let url = input.url.trim();
    let notes = input.notes.trim();
    if username.is_empty() || username.len() > 200 || username.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Error::bad("Enter a valid username or email (1–200 characters)."));
    }
    if url.len() > 512 || url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Error::bad("Keep login URLs within 512 characters."));
    }
    if notes.len() > 1_000 {
        return Err(Error::bad("Keep credential notes within 1,000 characters."));
    }
    let existing = read_credentials(secrets, book_id)?;
    let password = if input.password.is_empty() {
        existing
            .map(|cred| cred.password)
            .filter(|pw| !pw.is_empty())
            .ok_or_else(|| Error::bad("Enter a password for this bookmaker."))?
    } else {
        if input.password.len() > 256 || input.password.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(Error::bad("Password must be 1–256 printable characters."));
        }
        input.password.clone()
    };
    let record = BookCredentials {
        username: username.to_owned(),
        password,
        url: url.to_owned(),
        notes: notes.to_owned(),
    };
    let encoded = serde_json::to_string(&record)
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Could not encode credentials."))?;
    secrets.save(&credential_secret_key(book_id), Some(&encoded))?;
    Ok(())
}

/// Removes private login credentials for `book_id` from `secrets.sqlite`.
pub fn clear_credentials(secrets: &Secrets, book_id: &str) -> Result<()> {
    secrets.save(&credential_secret_key(book_id), None)?;
    Ok(())
}

/// HTTP handler for `PUT /api/books/{id}/balance`; logs the current cash balance for a bookmaker.
pub async fn put_balance(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<BalanceInput>,
) -> Result<Json<Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved = save_balance(&tx, &id, &input)?;
    tx.commit()?;
    Ok(Json(json!({
        "book": id,
        "balance": saved.balance_pence as f64 / 100.0,
        "balance_pence": saved.balance_pence,
        "free_bet_balance": saved.free_bet_pence.map(|p| p as f64 / 100.0),
        "note": saved.note,
        "updated_at": saved.updated_at,
    })))
}

/// HTTP handler for `GET /api/books/{id}/credentials`; returns non-secret metadata (never the raw password).
pub async fn get_credentials_meta(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let db = app.store.open()?;
    store::get::<Book>(&db, "book", &id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    let cred = read_credentials(&app.secrets, &id)?;
    Ok(Json(match cred {
        Some(c) => json!({
            "has_credentials": true,
            "username": c.username,
            "url": c.url,
            "notes": c.notes,
        }),
        None => json!({
            "has_credentials": false,
            "username": "",
            "url": "",
            "notes": "",
        }),
    }))
}

/// HTTP handler for `PUT /api/books/{id}/credentials`; saves bookmaker login credentials into `secrets.sqlite`.
pub async fn put_credentials(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<CredentialsInput>,
) -> Result<StatusCode> {
    let db = app.store.open()?;
    store::get::<Book>(&db, "book", &id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    store_credentials(&app.secrets, &id, &input)?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `DELETE /api/books/{id}/credentials`; removes bookmaker login credentials from `secrets.sqlite`.
pub async fn remove_credentials(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    clear_credentials(&app.secrets, &id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `GET /api/books/directory`; returns all bookies with effective categories, balances, and vault flags.
pub async fn directory(State(app): State<Shared>) -> Result<Json<Vec<Row<DirectoryEntry>>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let books = store::list::<Book>(&tx, "book")?;
    let balances = all_balances(&tx)?;
    let welcomes = all_welcome_offers(&tx)?;
    let blocked = blocked(&books, settings::read(&tx)?.share_linked_blocks);
    let mut rows: Vec<_> = books
        .iter()
        .map(|row| {
            let saved_category = Category::from(&row.value.status);
            let category = if blocked.contains(row.id.as_str()) {
                Category::Gubbed
            } else {
                saved_category
            };
            let bal = balances.get(&row.id);
            let has_credentials = app
                .secrets
                .get(&credential_secret_key(&row.id))
                .ok()
                .flatten()
                .is_some();
            Row {
                id: row.id.clone(),
                value: DirectoryEntry {
                    summary: Summary {
                        name: row.value.name.clone(),
                        feed: row.value.feed.clone(),
                        related_to: row.value.related_to.clone(),
                        saved_category,
                    },
                    category,
                    balance: bal.map(|b| b.balance_pence as f64 / 100.0),
                    free_bet_balance: bal
                        .and_then(|b| b.free_bet_pence)
                        .map(|p| p as f64 / 100.0),
                    balance_updated_at: bal.map(|b| b.updated_at),
                    has_credentials,
                    welcome_offer: welcomes.get(&row.id).cloned(),
                },
            }
        })
        .collect();
    rows.sort_by_key(|row| row.value.summary.name.to_lowercase());
    Ok(Json(rows))
}

/// Loads a saved bookmaker and rejects it if directly or transitively gubbed.
pub fn active(db: &Connection, id: &str) -> Result<Book> {
    if settings::read(db)?.share_linked_blocks {
        let books = store::list::<Book>(db, "book")?;
        if blocked(&books, true).contains(id) {
            return Err(Error::bad("This bookmaker is blocked."));
        }
    }
    let book: Book = store::get(db, "book", id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    if book.status == Status::Blocked {
        return Err(Error::bad("This bookmaker is blocked."));
    }
    Ok(book)
}

/// Computes the set of blocked bookmaker IDs, traversing linked firms when `include_linked` is set.
fn blocked(books: &[Row<Book>], include_linked: bool) -> HashSet<&str> {
    let mut result: HashSet<_> = books
        .iter()
        .filter(|book| book.value.status == Status::Blocked)
        .map(|book| book.id.as_str())
        .collect();
    if !include_linked {
        return result;
    }
    let mut queue: Vec<_> = result.iter().copied().collect();
    while let Some(id) = queue.pop() {
        for row in books {
            let Some(parent) = row.value.related_to.as_deref() else {
                continue;
            };
            let other = if row.id == id {
                parent
            } else if parent == id {
                &row.id
            } else {
                continue;
            };
            if result.insert(other) {
                queue.push(other);
            }
        }
    }
    result
}

/// HTTP handler for `GET /api/books`; returns all non-gubbed bookmakers.
pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Summary>>>> {
    let db = app.store.open()?;
    Ok(Json(
        visible(&db)?
            .into_iter()
            .map(|row| Row {
                id: row.id,
                value: Summary {
                    name: row.value.name,
                    feed: row.value.feed,
                    related_to: row.value.related_to,
                    saved_category: Category::from(&row.value.status),
                },
            })
            .collect(),
    ))
}

/// Returns all non-blocked bookmakers sorted alphabetically by display name.
pub fn visible(db: &Connection) -> Result<Vec<Row<Book>>> {
    let books = store::list::<Book>(db, "book")?;
    let blocked = blocked(&books, settings::read(db)?.share_linked_blocks);
    let mut visible: Vec<_> = books
        .iter()
        .filter(|row| !blocked.contains(row.id.as_str()))
        .map(|row| Row {
            id: row.id.clone(),
            value: row.value.clone(),
        })
        .collect();
    visible.sort_by_key(|row| row.value.name.to_lowercase());
    Ok(visible)
}

/// Updates a bookmaker's `related_to` similar-prices link after checking for cycles.
pub fn set_link(db: &Connection, id: &str, related_to: Option<String>) -> Result<()> {
    let mut book = active(db, id)?;
    check_link_cycle(db, id, related_to.as_deref())?;
    book.related_to = related_to;
    store::put(db, "book", id, &book)
}

/// Walks the `related_to` chain from `related_to` and fails if it loops back to `id`.
pub fn check_link_cycle(db: &Connection, id: &str, related_to: Option<&str>) -> Result<()> {
    let mut next = related_to.map(str::to_owned);
    let mut visited = HashSet::from([id.to_owned()]);
    while let Some(parent) = next {
        if !visited.insert(parent.clone()) {
            return Err(Error::bad("That link would create a loop."));
        }
        next = store::get::<Book>(db, "book", &parent)?.and_then(|book| book.related_to);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Input {
    name: String,
    feed: String,
    category: Option<Category>,
    #[serde(default, deserialize_with = "deserialize_optional_link")]
    related_to: Option<Option<String>>,
}

fn deserialize_optional_link<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<String>::deserialize(deserializer)?;
    let cleaned = value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    Ok(Some(cleaned))
}

/// HTTP handler for `POST /api/books`; adds a new bookmaker record.
pub async fn add(State(app): State<Shared>, Json(input): Json<Input>) -> Result<StatusCode> {
    save(&app.store, None, input)?;
    Ok(StatusCode::CREATED)
}

/// HTTP handler for `PUT /api/books/{id}`; edits an existing bookmaker record.
pub async fn edit(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<Input>,
) -> Result<StatusCode> {
    save(&app.store, Some(&id), input)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Validates bookmaker fields, checks uniqueness and link acyclicity, and writes to SQLite.
fn save(store: &store::Store, id: Option<&str>, input: Input) -> Result<()> {
    let name = input.name.trim();
    let feed = input.feed.trim().to_ascii_lowercase();
    let identity = identity(name);
    if name.len() > 100 || identity.is_empty() || !valid_feed(&feed) {
        return Err(Error::bad(
            "Enter a bookmaker name and an optional provider feed key.",
        ));
    }
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists = store::list::<Book>(&tx, "book")?
        .iter()
        .any(|row| Some(row.id.as_str()) != id && identity == self::identity(&row.value.name));
    if exists || (id.is_none() && store::get::<Book>(&tx, "book", &identity)?.is_some()) {
        return Err(Error(
            StatusCode::CONFLICT,
            "This bookmaker is already saved.",
        ));
    }
    let mut book = match id {
        Some(id) => store::get(&tx, "book", id)?
            .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?,
        None => Book {
            name: String::new(),
            feed: String::new(),
            status: Status::Placeholder,
            related_to: None,
            details: BTreeMap::new(),
        },
    };
    book.name = name.into();
    match input.category {
        Some(Category::Good) => book.status = Status::Known,
        Some(Category::Gubbed) => book.status = Status::Blocked,
        Some(Category::Prospective) => book.status = Status::Prospect,
        None if !feed.is_empty() && book.status == Status::Placeholder => {
            book.status = Status::Known
        }
        None => {}
    }
    book.feed = feed;
    let target_id = id.unwrap_or(&identity);
    if let Some(related_to) = input.related_to {
        if let Some(parent) = related_to.as_deref() {
            active(&tx, parent)?;
            check_link_cycle(&tx, target_id, Some(parent))?;
        }
        book.related_to = related_to;
    }
    store::put(&tx, "book", target_id, &book)?;
    tx.commit()?;
    Ok(())
}

/// Checks that an optional provider feed key is at most 64 ASCII alphanumeric/`_`/`-` characters.
pub fn valid_feed(feed: &str) -> bool {
    feed.len() <= 64
        && feed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Normalises a bookmaker display name into a lowercase alphanumeric brand identifier.
pub fn identity(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let brand = [
        " united kingdom",
        " great britain",
        " uk",
        "_uk",
        " (uk)",
        " sportsbook",
    ]
    .iter()
    .find_map(|suffix| lower.strip_suffix(suffix))
    .unwrap_or(&lower);
    brand.chars().filter(char::is_ascii_alphanumeric).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_store(label: &str) -> (PathBuf, store::Store) {
        let dir = std::env::temp_dir().join(format!("dockodds-books-{label}-{}", store::id()));
        let store = store::Store::new(&dir).unwrap();
        (dir, store)
    }

    fn sample_book(name: &str, status: Status, related_to: Option<&str>) -> Book {
        Book {
            name: name.into(),
            feed: identity(name),
            status,
            related_to: related_to.map(str::to_owned),
            details: BTreeMap::new(),
        }
    }

    #[test]
    fn normalises_identities_and_validates_feeds() {
        assert_eq!(identity("Bet365 UK"), "bet365");
        assert_eq!(identity("William Hill (UK)"), "williamhill");
        assert_eq!(identity("Paddy Power Sportsbook"), "paddypower");
        assert_eq!(identity("888 Sport United Kingdom"), "888sport");
        assert!(valid_feed("ladbrokes_uk"));
        assert!(valid_feed("bet-365"));
        assert!(!valid_feed("bad feed"));
        assert!(!valid_feed(&"a".repeat(65)));
    }

    #[test]
    fn propagates_linked_blocks_only_when_enabled() {
        let books = vec![
            Row {
                id: "a".into(),
                value: sample_book("Alpha", Status::Blocked, None),
            },
            Row {
                id: "b".into(),
                value: sample_book("Beta", Status::Known, Some("a")),
            },
            Row {
                id: "c".into(),
                value: sample_book("Gamma", Status::Known, Some("b")),
            },
            Row {
                id: "d".into(),
                value: sample_book("Delta", Status::Known, None),
            },
        ];
        assert_eq!(blocked(&books, false), HashSet::from(["a"]));
        assert_eq!(blocked(&books, true), HashSet::from(["a", "b", "c"]));
    }

    #[test]
    fn rejects_direct_and_indirect_link_cycles() {
        let (dir, store) = temp_store("cycles");
        let db = store.open().unwrap();
        store::put(&db, "book", "a", &sample_book("Alpha", Status::Known, None)).unwrap();
        store::put(&db, "book", "b", &sample_book("Beta", Status::Known, None)).unwrap();
        store::put(&db, "book", "c", &sample_book("Gamma", Status::Known, None)).unwrap();

        assert!(set_link(&db, "a", Some("a".into())).is_err());
        set_link(&db, "b", Some("a".into())).unwrap();
        set_link(&db, "c", Some("b".into())).unwrap();
        assert!(set_link(&db, "a", Some("c".into())).is_err());
        set_link(&db, "c", None).unwrap();

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saves_books_and_rejects_duplicate_names() {
        let (dir, store) = temp_store("save");
        save(
            &store,
            None,
            Input {
                name: "Coral UK".into(),
                feed: "CORAL".into(),
                category: Some(Category::Good),
                related_to: None,
            },
        )
        .unwrap();

        let dup = save(
            &store,
            None,
            Input {
                name: "Coral".into(),
                feed: "coral".into(),
                category: Some(Category::Prospective),
                related_to: None,
            },
        );
        assert_eq!(dup.unwrap_err().0, StatusCode::CONFLICT);

        save(
            &store,
            None,
            Input {
                name: "Midnite".into(),
                feed: String::new(),
                category: Some(Category::Good),
                related_to: Some(Some("coral".into())),
            },
        )
        .unwrap();

        let db = store.open().unwrap();
        let saved: Book = store::get(&db, "book", "coral").unwrap().unwrap();
        assert_eq!(saved.feed, "coral");
        assert_eq!(saved.status, Status::Known);
        let mapped: Book = store::get(&db, "book", "midnite").unwrap().unwrap();
        assert_eq!(mapped.related_to.as_deref(), Some("coral"));

        let _ = std::fs::remove_dir_all(dir);
    }
}
