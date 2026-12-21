//! ============================================================================
//! Module:      crate::daily_offers
//! Purpose:     Per-bookmaker daily spinner / free-to-play / daily offer registry,
//!              daily completion log (UK midnight reset), and one-click To-do creation.
//! Details:     Stores each bookmaker's daily offer config in `book-daily-offer`
//!              and per-day UK completion logs in `daily-offer-log`, powering both
//!              the card-based Daily Offers UI page and `/api/v1/daily-offers/*`.
//! ============================================================================

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    books::{self, Book},
    calculator::Mode,
    ev::{self, HistoricalRates},
    server::{Error, Result, Shared},
    settings::valid_stake,
    store,
    tasks::{self, Filters, Format, Plan, Task},
};

const MAX_TITLE_BYTES: usize = 120;
const MAX_URL_BYTES: usize = 512;
const MAX_NOTES_BYTES: usize = 1_000;
const MAX_COMPLETION_NOTE_BYTES: usize = 500;
const MAX_DAILY_BETS_PER_CALL: u16 = 20;

/// Category of daily recurring offer attached to a bookmaker.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DailyOfferKind {
    #[default]
    Spinner,
    FreeGame,
    DailyOffer,
    PriceBoost,
}

/// Configuration for a bookmaker's daily spinner, free-to-play game, or daily offer.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DailyOffer {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub title: String,
    #[serde(default)]
    pub kind: DailyOfferKind,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub notes: String,
}

fn default_true() -> bool {
    true
}

/// Recorded outcome when a user or agent completes today's daily offer.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DailyOutcome {
    #[default]
    Done,
    WonFreeBet,
    AddedOffer,
    Skipped,
}

/// Per-bookmaker daily completion entry keyed by UK calendar date (`Europe/London`).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DailyCompletion {
    pub book: String,
    pub date: NaiveDate,
    #[serde(default)]
    pub outcome: DailyOutcome,
    #[serde(default)]
    pub note: String,
    pub completed_at: DateTime<Utc>,
}

/// Lightweight workspace summary included in `GET /api/settings` to toggle the Daily Offers nav tab.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct DailySummary {
    pub configured_count: usize,
    pub done_today: usize,
    pub remaining_today: usize,
}

/// One card item returned by `GET /api/daily-offers` and `GET /api/v1/daily-offers`.
#[derive(Clone, Debug, Serialize)]
pub struct DailyOfferItem {
    pub book: String,
    pub book_name: String,
    pub offer: DailyOffer,
    pub done_today: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion: Option<DailyCompletion>,
}

/// Full daily offers board payload for the current UK date.
#[derive(Debug, Serialize)]
pub struct DailyBoard {
    pub date: NaiveDate,
    pub total: usize,
    pub done_today: usize,
    pub remaining_today: usize,
    pub items: Vec<DailyOfferItem>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub pending_only: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct MarkDoneInput {
    #[serde(default)]
    pub outcome: Option<DailyOutcome>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct DailyBetsInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub qualifying_count: u8,
    #[serde(default)]
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub free_count: u8,
    #[serde(default)]
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub stake_returned: bool,
    #[serde(default)]
    pub min_odds: Option<f64>,
    #[serde(default)]
    pub due: Option<NaiveDate>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub mark_done: Option<bool>,
    #[serde(default)]
    pub allow_negative_ev: bool,
}

fn uk_today() -> NaiveDate {
    Utc::now().with_timezone(&London).date_naive()
}

fn completion_key(book_id: &str, date: NaiveDate) -> String {
    format!("{book_id}:{date}")
}

fn valid_https_url(url: &str) -> bool {
    url.is_empty()
        || (url.len() <= MAX_URL_BYTES
            && url.starts_with("https://")
            && url.len() > "https://".len()
            && !url
                .bytes()
                .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace()))
}

/// Validates and normalises a `DailyOffer` configuration before persisting.
pub fn validate_offer(input: DailyOffer) -> Result<DailyOffer> {
    let title = input.title.trim();
    if title.is_empty() || title.len() > MAX_TITLE_BYTES {
        return Err(Error::bad(
            "Enter a daily offer name up to 120 characters.",
        ));
    }
    let url = input.url.trim();
    if !valid_https_url(url) {
        return Err(Error::bad(
            "Enter a valid https:// URL for the daily offer (or leave blank).",
        ));
    }
    let notes = input.notes.trim();
    if notes.len() > MAX_NOTES_BYTES {
        return Err(Error::bad("Keep daily offer notes under 1,000 characters."));
    }
    Ok(DailyOffer {
        enabled: input.enabled,
        title: title.to_owned(),
        kind: input.kind,
        url: url.to_owned(),
        notes: notes.to_owned(),
    })
}

/// Loads all saved daily offer configurations keyed by bookmaker ID.
pub fn all_daily_offers(db: &Connection) -> Result<BTreeMap<String, DailyOffer>> {
    let rows = store::list::<DailyOffer>(db, "book-daily-offer")?;
    Ok(rows.into_iter().map(|row| (row.id, row.value)).collect())
}

/// Resolves a bookmaker ID or display name (case-insensitively) to its canonical saved ID.
fn resolve_book_id(db: &Connection, query: &str) -> Result<(String, Book)> {
    let clean = query.trim();
    if clean.is_empty() || clean.len() > 100 {
        return Err(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."));
    }
    if let Some(book) = store::get::<Book>(db, "book", clean)? {
        return Ok((clean.to_owned(), book));
    }
    for row in store::list::<Book>(db, "book")? {
        if row.id.eq_ignore_ascii_case(clean) || row.value.name.eq_ignore_ascii_case(clean) {
            return Ok((row.id, row.value));
        }
    }
    Err(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))
}

/// Builds today's daily offers board across all active (non-gubbed) bookmakers with enabled daily offers.
pub fn build_board(db: &Connection, date: NaiveDate, pending_only: bool) -> Result<DailyBoard> {
    let active_books = books::visible(db)?;
    let configs = all_daily_offers(db)?;
    let mut items = Vec::new();
    let mut total = 0usize;
    let mut done_today = 0usize;

    for row in active_books {
        let Some(offer) = configs.get(&row.id) else {
            continue;
        };
        if !offer.enabled {
            continue;
        }
        total = total.saturating_add(1);
        let completion =
            store::get::<DailyCompletion>(db, "daily-offer-log", &completion_key(&row.id, date))?;
        let is_done = completion.is_some();
        if is_done {
            done_today = done_today.saturating_add(1);
        }
        if pending_only && is_done {
            continue;
        }
        items.push(DailyOfferItem {
            book: row.id,
            book_name: row.value.name,
            offer: offer.clone(),
            done_today: is_done,
            completion,
        });
    }

    // Order pending offers first, then alphabetically by bookmaker name.
    items.sort_by(|a, b| {
        a.done_today
            .cmp(&b.done_today)
            .then_with(|| a.book_name.to_lowercase().cmp(&b.book_name.to_lowercase()))
    });

    Ok(DailyBoard {
        date,
        total,
        done_today,
        remaining_today: total.saturating_sub(done_today),
        items,
    })
}

/// Computes the lightweight summary for `GET /api/settings` so the UI shows/hides the Daily Offers tab.
pub fn summary(db: &Connection) -> Result<DailySummary> {
    let board = build_board(db, uk_today(), false)?;
    Ok(DailySummary {
        configured_count: board.total,
        done_today: board.done_today,
        remaining_today: board.remaining_today,
    })
}

/// HTTP handler for `GET /api/daily-offers` and `GET /api/v1/daily-offers`.
pub async fn list(
    State(app): State<Shared>,
    Query(query): Query<ListQuery>,
) -> Result<Json<DailyBoard>> {
    let db = app.store.open()?;
    Ok(Json(build_board(&db, uk_today(), query.pending_only)?))
}

/// HTTP handler for `PUT /api/books/{id}/daily-offer` and `PUT /api/v1/bookmakers/{id}/daily-offer`.
pub async fn put_book_daily_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<DailyOffer>,
) -> Result<Json<Value>> {
    let offer = validate_offer(input)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, book) = resolve_book_id(&tx, &id)?;
    books::active(&tx, &book_id)?;
    store::put(&tx, "book-daily-offer", &book_id, &offer)?;
    tx.commit()?;
    Ok(Json(json!({
        "book": book_id,
        "book_name": book.name,
        "daily_offer": offer,
    })))
}

/// HTTP handler for `DELETE /api/books/{id}/daily-offer` and `DELETE /api/v1/bookmakers/{id}/daily-offer`.
pub async fn delete_book_daily_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, _) = resolve_book_id(&tx, &id)?;
    store::remove(&tx, "book-daily-offer", &book_id)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `POST /api/daily-offers/{id}/done` and `POST /api/v1/daily-offers/{id}/done`.
pub async fn mark_done(
    State(app): State<Shared>,
    Path(id): Path<String>,
    input: Option<Json<MarkDoneInput>>,
) -> Result<Json<DailyCompletion>> {
    let payload = input.map(|Json(v)| v).unwrap_or_default();
    let note = payload.note.trim();
    if note.len() > MAX_COMPLETION_NOTE_BYTES {
        return Err(Error::bad("Keep daily completion notes under 500 characters."));
    }
    let date = uk_today();
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, _) = resolve_book_id(&tx, &id)?;
    books::active(&tx, &book_id)?;
    let record = DailyCompletion {
        book: book_id.clone(),
        date,
        outcome: payload.outcome.unwrap_or(DailyOutcome::Done),
        note: note.to_owned(),
        completed_at: Utc::now(),
    };
    store::put(&tx, "daily-offer-log", &completion_key(&book_id, date), &record)?;
    tx.commit()?;
    Ok(Json(record))
}

/// HTTP handler for `DELETE /api/daily-offers/{id}/done` and `DELETE /api/v1/daily-offers/{id}/done`.
pub async fn undo_done(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let date = uk_today();
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, _) = resolve_book_id(&tx, &id)?;
    store::remove(&tx, "daily-offer-log", &completion_key(&book_id, date))?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `POST /api/daily-offers/{id}/bets` and `POST /api/v1/daily-offers/{id}/bets`.
/// Creates qualifying and/or free-bet To-dos (grouped together) and marks today's daily offer done atomically.
pub async fn add_bets(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<DailyBetsInput>,
) -> Result<(StatusCode, Json<Value>)> {
    let total = u16::from(input.qualifying_count) + u16::from(input.free_count);
    if total == 0 || total > MAX_DAILY_BETS_PER_CALL {
        return Err(Error::bad(
            "Choose between 1 and 20 qualifying and/or free bets to add.",
        ));
    }
    if input.qualifying_count > 0 && input.qualifying_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad(
            "Enter a positive qualifying stake up to £10,000.",
        ));
    }
    if input.free_count > 0 && input.free_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad(
            "Enter a positive free bet stake up to £10,000.",
        ));
    }
    if input
        .min_odds
        .is_some_and(|v| !v.is_finite() || !(1.01..=10_000.0).contains(&v))
    {
        return Err(Error::bad("Enter minimum back odds between 1.01 and 10,000."));
    }
    let note = input.note.trim();
    if note.len() > 4_000 {
        return Err(Error::bad("Keep notes within 4,000 bytes."));
    }

    let date = uk_today();
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, book) = resolve_book_id(&tx, &id)?;
    books::active(&tx, &book_id)?;
    let daily_cfg = store::get::<DailyOffer>(&tx, "book-daily-offer", &book_id)?;

    let rates = HistoricalRates::load(&tx)?;
    let offer_ev = ev::evaluate_batch(
        &rates,
        input.qualifying_count,
        input.qualifying_stake,
        Format::Single,
        input.free_count,
        input.free_stake,
        Format::Single,
        input.stake_returned,
    );
    if !input.allow_negative_ev && offer_ev.evaluable && !offer_ev.profitable {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "skipped_negative_ev": true,
                "added": 0,
                "ev": offer_ev,
                "todos": [],
            })),
        ));
    }

    let base_title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if let Some(ref cfg) = daily_cfg {
                format!("{} — {}", book.name, cfg.title)
            } else {
                format!("{} — Daily offer", book.name)
            }
        });
    if base_title.len() > 200 {
        return Err(Error::bad("Keep the offer title within 200 characters."));
    }

    let offer_group = if total > 1 {
        Some(format!("daily-{book_id}-{date}-{}", &store::id()[..6]))
    } else {
        None
    };
    let offer_label = offer_group.as_ref().map(|_| base_title.clone());

    let qual_plan = Plan {
        due: input.due,
        filters: Filters {
            min_back: input.min_odds,
            ..Filters::default()
        },
        free_stake_returned: false,
        ..Plan::default()
    };
    let free_plan = Plan {
        due: input.due,
        free_stake_returned: input.stake_returned,
        ..Plan::default()
    };

    let mut created_ids = Vec::with_capacity(usize::from(total));
    for i in 1..=input.qualifying_count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(&base_title, Mode::Qualifying, i, input.qualifying_count, total),
            mode: Mode::Qualifying,
            stake: input.qualifying_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: note.to_owned(),
            plan: qual_plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let task_id = store::id();
        store::put(&tx, "task", &task_id, &task)?;
        created_ids.push(task_id);
    }
    for i in 1..=input.free_count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(&base_title, Mode::Freebet, i, input.free_count, total),
            mode: Mode::Freebet,
            stake: input.free_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: note.to_owned(),
            plan: free_plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let task_id = store::id();
        store::put(&tx, "task", &task_id, &task)?;
        created_ids.push(task_id);
    }

    let should_mark_done = input.mark_done.unwrap_or(true);
    let completion = if should_mark_done {
        let outcome = if input.free_count > 0 && input.qualifying_count == 0 {
            DailyOutcome::WonFreeBet
        } else {
            DailyOutcome::AddedOffer
        };
        let record = DailyCompletion {
            book: book_id.clone(),
            date,
            outcome,
            note: note.chars().take(MAX_COMPLETION_NOTE_BYTES).collect(),
            completed_at: Utc::now(),
        };
        store::put(&tx, "daily-offer-log", &completion_key(&book_id, date), &record)?;
        Some(record)
    } else {
        None
    };

    tx.commit()?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "skipped_negative_ev": false,
            "book": book_id,
            "book_name": book.name,
            "offer_group": offer_group,
            "added": created_ids.len(),
            "task_ids": created_ids,
            "ev": offer_ev,
            "completion": completion,
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_daily_offer_bounds_and_https_urls() {
        let ok = validate_offer(DailyOffer {
            enabled: true,
            title: "  Wonder Wheel ".into(),
            kind: DailyOfferKind::Spinner,
            url: "https://games.paddypower.com/c/wonder-wheel".into(),
            notes: "Free daily spin".into(),
        });
        assert!(ok.is_ok());

        let blank_url = validate_offer(DailyOffer {
            enabled: true,
            title: "Prize Machine".into(),
            kind: DailyOfferKind::Spinner,
            url: "".into(),
            notes: "".into(),
        });
        assert!(blank_url.is_ok());

        let bad_js = validate_offer(DailyOffer {
            enabled: true,
            title: "Bad".into(),
            kind: DailyOfferKind::Spinner,
            url: "javascript:alert(1)".into(),
            notes: "".into(),
        });
        assert!(bad_js.is_err());

        let empty_title = validate_offer(DailyOffer {
            enabled: true,
            title: "   ".into(),
            kind: DailyOfferKind::Spinner,
            url: "".into(),
            notes: "".into(),
        });
        assert!(empty_title.is_err());
    }
}
