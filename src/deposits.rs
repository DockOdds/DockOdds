//! ============================================================================
//! Module:      crate::deposits
//! Purpose:     Per-bookmaker and per-exchange (Smarkets, Betfair, Matchbook)
//!              deposit/withdrawal ledger, exchange balance store, and bankroll
//!              rollup API handlers.
//! Details:     Stores exchange cash balances in `exchange-balance` and
//!              individual deposit/withdrawal transactions in `deposit-entry`
//!              using signed integer pence (`i64`), updating venue balances
//!              atomically in immediate SQLite transactions.
//! ============================================================================

use std::collections::BTreeMap;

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
    books::{self, AccountBalance, Book},
    calculator::pence,
    server::{Error, Result, Shared},
    store,
};

/// Official HTTPS cashier / deposit page URLs for lay exchanges and UK bookmakers.
fn official_deposit_url(venue_id: &str) -> Option<&'static str> {
    match venue_id.trim().to_ascii_lowercase().as_str() {
        "smarkets" => Some("https://smarkets.com/account/deposit"),
        "betfair_ex_uk" | "betfair" | "betfairsbuk" => {
            Some("https://myaccount.betfair.com/payments/deposit")
        }
        "matchbook" => Some("https://www.matchbook.com/account/deposit"),
        "skybet" => Some("https://www.skybet.com/"),
        "paddypower" => Some("https://www.paddypower.com/"),
        "coral" => Some("https://sports.coral.co.uk/"),
        "ladbrokes" => Some("https://sports.ladbrokes.com/"),
        "bet365" => Some("https://www.bet365.com/"),
        "williamhill" => Some("https://sports.williamhill.com/"),
        "betfred" => Some("https://www.betfred.com/"),
        "betmgm" => Some("https://www.betmgm.co.uk/"),
        "betvictor" => Some("https://www.betvictor.com/en-gb/sports"),
        "betway" => Some("https://betway.com/en-gb/sports"),
        "888sport" => Some("https://www.888sport.com/"),
        "boylesports" => Some("https://www.boylesports.com/"),
        "unibet" => Some("https://www.unibet.co.uk/"),
        "virginbet" => Some("https://www.virginbet.com/"),
        "livescorebet" => Some("https://www.livescorebet.com/uk/"),
        "talksportbet" => Some("https://www.talksportbet.com/en-gb/sports"),
        "betuk" => Some("https://www.betuk.com/"),
        "midnite" => Some("https://www.midnite.com/"),
        "10bet" => Some("https://www.10bet.co.uk/"),
        "247bet" => Some("https://www.247bet.com/"),
        "kwiff" => Some("https://kwiff.com/sports/"),
        "quinnbet" => Some("https://www.quinnbet.com/"),
        _ => None,
    }
}

/// Maximum single deposit/withdrawal or exchange balance accepted (£10,000,000).
const MAX_AMOUNT_POUNDS: f64 = 10_000_000.0;
/// Maximum byte length for deposit/withdrawal notes.
const MAX_NOTE_BYTES: usize = 500;
/// Maximum number of recent transactions returned in the summary payload.
const MAX_RECENT_ENTRIES: usize = 50;

/// Supported lay exchanges with first-class balance and deposit tracking.
const EXCHANGES: &[(&str, &str)] = &[
    ("smarkets", "Smarkets"),
    ("betfair_ex_uk", "Betfair Exchange"),
    ("matchbook", "Matchbook"),
];

/// Venue category for a deposit or withdrawal record.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VenueKind {
    Bookmaker,
    Exchange,
}

/// Cash movement direction relative to the bookmaker or exchange account.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CashDirection {
    #[default]
    Deposit,
    Withdrawal,
}

/// Persisted deposit or withdrawal transaction stored in integer pence.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DepositEntry {
    pub venue_kind: VenueKind,
    pub venue_id: String,
    pub venue_name: String,
    pub direction: CashDirection,
    pub amount_pence: i64,
    #[serde(default)]
    pub balance_after_pence: Option<i64>,
    #[serde(default)]
    pub note: String,
    pub recorded_at: DateTime<Utc>,
}

/// Request payload for `POST /api/deposits` and `POST /api/v1/deposits`.
#[derive(Debug, Deserialize)]
pub struct RecordDepositInput {
    pub venue_kind: VenueKind,
    pub venue_id: String,
    #[serde(default)]
    pub direction: CashDirection,
    pub amount: f64,
    #[serde(default = "default_true")]
    pub update_balance: bool,
    #[serde(default)]
    pub note: String,
}

/// Request payload for `PUT /api/exchanges/{id}/balance` and `PUT /api/v1/exchanges/{id}/balance`.
#[derive(Debug, Deserialize)]
pub struct ExchangeBalanceInput {
    pub balance: f64,
    #[serde(default)]
    pub note: String,
}

/// Per-exchange bankroll snapshot returned in `GET /api/deposits`.
#[derive(Clone, Debug, Serialize)]
pub struct ExchangeSummary {
    pub id: String,
    pub name: String,
    pub balance: Option<f64>,
    pub balance_pence: Option<i64>,
    pub updated_at: Option<DateTime<Utc>>,
    pub total_deposited_pence: i64,
    pub total_withdrawn_pence: i64,
    pub net_deposited_pence: i64,
    pub deposit_url: Option<String>,
    pub assist_supported: bool,
}

/// Per-bookmaker bankroll & deposit rollup returned in `GET /api/deposits`.
#[derive(Clone, Debug, Serialize)]
pub struct BookmakerDepositSummary {
    pub id: String,
    pub name: String,
    pub balance: Option<f64>,
    pub balance_pence: Option<i64>,
    pub total_deposited_pence: i64,
    pub total_withdrawn_pence: i64,
    pub net_deposited_pence: i64,
    pub deposit_url: Option<String>,
    pub assist_supported: bool,
}

/// Transaction item including its SQLite record ID for display or deletion.
#[derive(Clone, Debug, Serialize)]
pub struct DepositEntryRow {
    pub id: String,
    #[serde(flatten)]
    pub entry: DepositEntry,
}

/// Full deposits & balances board returned by `GET /api/deposits` and `GET /api/v1/deposits`.
#[derive(Debug, Serialize)]
pub struct DepositsReport {
    pub total_deposited_pence: i64,
    pub total_withdrawn_pence: i64,
    pub net_deposited_pence: i64,
    pub total_bookmaker_balance_pence: i64,
    pub total_exchange_balance_pence: i64,
    pub total_balance_pence: i64,
    pub exchanges: Vec<ExchangeSummary>,
    pub bookmakers: Vec<BookmakerDepositSummary>,
    pub recent: Vec<DepositEntryRow>,
}

fn default_true() -> bool {
    true
}

/// Resolves an exchange ID or display name (case-insensitively) to `(canonical_id, display_name)`.
pub fn resolve_exchange(query: &str) -> Result<(&'static str, &'static str)> {
    let clean = query.trim();
    for &(id, name) in EXCHANGES {
        if id.eq_ignore_ascii_case(clean)
            || name.eq_ignore_ascii_case(clean)
            || (id == "betfair_ex_uk" && clean.eq_ignore_ascii_case("betfair"))
        {
            return Ok((id, name));
        }
    }
    Err(Error(
        StatusCode::NOT_FOUND,
        "Choose a supported exchange (smarkets, betfair_ex_uk, or matchbook).",
    ))
}

/// Loads all saved exchange balances keyed by canonical exchange ID.
pub fn all_exchange_balances(db: &Connection) -> Result<BTreeMap<String, AccountBalance>> {
    let rows = store::list::<AccountBalance>(db, "exchange-balance")?;
    Ok(rows.into_iter().map(|row| (row.id, row.value)).collect())
}

/// Builds the full bankroll, exchange balances, and recent deposits/withdrawals report.
pub fn build_report(db: &Connection) -> Result<DepositsReport> {
    let all_entries = store::list::<DepositEntry>(db, "deposit-entry")?;
    let book_balances = books::all_balances(db)?;
    let exchange_balances = all_exchange_balances(db)?;
    let active_books = books::visible(db)?;

    let mut total_deposited_pence = 0i64;
    let mut total_withdrawn_pence = 0i64;
    let mut per_venue: BTreeMap<(u8, String), (i64, i64)> = BTreeMap::new();

    for row in &all_entries {
        let kind_tag = match row.value.venue_kind {
            VenueKind::Exchange => 0u8,
            VenueKind::Bookmaker => 1u8,
        };
        let slot = per_venue
            .entry((kind_tag, row.value.venue_id.clone()))
            .or_insert((0, 0));
        match row.value.direction {
            CashDirection::Deposit => {
                total_deposited_pence = total_deposited_pence.saturating_add(row.value.amount_pence);
                slot.0 = slot.0.saturating_add(row.value.amount_pence);
            }
            CashDirection::Withdrawal => {
                total_withdrawn_pence = total_withdrawn_pence.saturating_add(row.value.amount_pence);
                slot.1 = slot.1.saturating_add(row.value.amount_pence);
            }
        }
    }

    let mut total_exchange_balance_pence = 0i64;
    let mut exchanges = Vec::with_capacity(EXCHANGES.len());
    for &(id, name) in EXCHANGES {
        let bal = exchange_balances.get(id);
        if let Some(b) = bal {
            total_exchange_balance_pence = total_exchange_balance_pence.saturating_add(b.balance_pence);
        }
        let (dep, wdr) = per_venue
            .get(&(0u8, id.to_owned()))
            .copied()
            .unwrap_or((0, 0));
        let deposit_url = official_deposit_url(id).map(str::to_owned);
        exchanges.push(ExchangeSummary {
            id: id.to_owned(),
            name: name.to_owned(),
            balance: bal.map(|b| b.balance_pence as f64 / 100.0),
            balance_pence: bal.map(|b| b.balance_pence),
            updated_at: bal.map(|b| b.updated_at),
            total_deposited_pence: dep,
            total_withdrawn_pence: wdr,
            net_deposited_pence: dep.saturating_sub(wdr),
            deposit_url,
            assist_supported: false,
        });
    }

    let mut total_bookmaker_balance_pence = 0i64;
    let mut bookmakers = Vec::with_capacity(active_books.len());
    for row in active_books {
        let bal = book_balances.get(&row.id);
        if let Some(b) = bal {
            total_bookmaker_balance_pence =
                total_bookmaker_balance_pence.saturating_add(b.balance_pence);
        }
        let (dep, wdr) = per_venue
            .get(&(1u8, row.id.clone()))
            .copied()
            .unwrap_or((0, 0));
        let deposit_url = official_deposit_url(&row.id).map(str::to_owned);
        bookmakers.push(BookmakerDepositSummary {
            id: row.id,
            name: row.value.name,
            balance: bal.map(|b| b.balance_pence as f64 / 100.0),
            balance_pence: bal.map(|b| b.balance_pence),
            total_deposited_pence: dep,
            total_withdrawn_pence: wdr,
            net_deposited_pence: dep.saturating_sub(wdr),
            deposit_url,
            assist_supported: false,
        });
    }

    let mut recent: Vec<DepositEntryRow> = all_entries
        .into_iter()
        .map(|row| DepositEntryRow {
            id: row.id,
            entry: row.value,
        })
        .collect();
    recent.sort_by_key(|a| std::cmp::Reverse(a.entry.recorded_at));
    recent.truncate(MAX_RECENT_ENTRIES);

    Ok(DepositsReport {
        total_deposited_pence,
        total_withdrawn_pence,
        net_deposited_pence: total_deposited_pence.saturating_sub(total_withdrawn_pence),
        total_bookmaker_balance_pence,
        total_exchange_balance_pence,
        total_balance_pence: total_bookmaker_balance_pence
            .saturating_add(total_exchange_balance_pence),
        exchanges,
        bookmakers,
        recent,
    })
}

/// HTTP handler for `GET /api/deposits` and `GET /api/v1/deposits`.
pub async fn list(State(app): State<Shared>) -> Result<Json<DepositsReport>> {
    let db = app.store.open()?;
    Ok(Json(build_report(&db)?))
}

/// HTTP handler for `PUT /api/exchanges/{id}/balance` and `PUT /api/v1/exchanges/{id}/balance`.
pub async fn put_exchange_balance(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<ExchangeBalanceInput>,
) -> Result<Json<Value>> {
    if !input.balance.is_finite() || !(0.0..=MAX_AMOUNT_POUNDS).contains(&input.balance) {
        return Err(Error::bad(
            "Enter an exchange balance between £0 and £10,000,000.",
        ));
    }
    let note = input.note.trim();
    if note.len() > MAX_NOTE_BYTES {
        return Err(Error::bad("Keep balance notes under 500 bytes."));
    }
    let (exchange_id, exchange_name) = resolve_exchange(&id)?;
    let record = AccountBalance {
        balance_pence: pence(input.balance),
        free_bet_pence: None,
        note: note.to_owned(),
        updated_at: Utc::now(),
    };

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, "exchange-balance", exchange_id, &record)?;
    tx.commit()?;

    Ok(Json(json!({
        "exchange": exchange_id,
        "exchange_name": exchange_name,
        "balance": record.balance_pence as f64 / 100.0,
        "balance_pence": record.balance_pence,
        "note": record.note,
        "updated_at": record.updated_at,
    })))
}

/// HTTP handler for `POST /api/deposits` and `POST /api/v1/deposits`.
/// Atomically records a deposit/withdrawal entry and adjusts the venue's stored cash balance.
pub async fn record(
    State(app): State<Shared>,
    Json(input): Json<RecordDepositInput>,
) -> Result<(StatusCode, Json<DepositEntryRow>)> {
    if !input.amount.is_finite() || !(0.01..=MAX_AMOUNT_POUNDS).contains(&input.amount) {
        return Err(Error::bad(
            "Enter a deposit or withdrawal amount between £0.01 and £10,000,000.",
        ));
    }
    let note = input.note.trim();
    if note.len() > MAX_NOTE_BYTES {
        return Err(Error::bad("Keep deposit notes under 500 bytes."));
    }
    let amount_pence = pence(input.amount);
    let now = Utc::now();

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let (venue_id, venue_name, balance_bucket) = match input.venue_kind {
        VenueKind::Exchange => {
            let (id, name) = resolve_exchange(&input.venue_id)?;
            (id.to_owned(), name.to_owned(), "exchange-balance")
        }
        VenueKind::Bookmaker => {
            let (id, book) = resolve_bookmaker(&tx, &input.venue_id)?;
            (id, book.name, "book-balance")
        }
    };

    let balance_after_pence = if input.update_balance {
        let existing = store::get::<AccountBalance>(&tx, balance_bucket, &venue_id)?;
        let prev = existing.as_ref().map(|b| b.balance_pence).unwrap_or(0);
        let next = match input.direction {
            CashDirection::Deposit => prev.saturating_add(amount_pence),
            CashDirection::Withdrawal => prev.saturating_sub(amount_pence).max(0),
        };
        let updated = AccountBalance {
            balance_pence: next,
            free_bet_pence: existing.and_then(|b| b.free_bet_pence),
            note: note.to_owned(),
            updated_at: now,
        };
        store::put(&tx, balance_bucket, &venue_id, &updated)?;
        Some(next)
    } else {
        None
    };

    let entry = DepositEntry {
        venue_kind: input.venue_kind,
        venue_id,
        venue_name,
        direction: input.direction,
        amount_pence,
        balance_after_pence,
        note: note.to_owned(),
        recorded_at: now,
    };
    let entry_id = store::id();
    store::put(&tx, "deposit-entry", &entry_id, &entry)?;
    tx.commit()?;

    Ok((
        StatusCode::CREATED,
        Json(DepositEntryRow {
            id: entry_id,
            entry,
        }),
    ))
}

/// HTTP handler for `DELETE /api/deposits/{id}` and `DELETE /api/v1/deposits/{id}`.
pub async fn remove(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    let clean = id.trim();
    if clean.is_empty() || clean.len() > 64 {
        return Err(Error(StatusCode::NOT_FOUND, "Deposit entry not found."));
    }
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(entry) = store::get::<DepositEntry>(&tx, "deposit-entry", clean)? else {
        return Err(Error(StatusCode::NOT_FOUND, "Deposit entry not found."));
    };
    if entry.balance_after_pence.is_some() {
        let bucket = match entry.venue_kind {
            VenueKind::Exchange => "exchange-balance",
            VenueKind::Bookmaker => "book-balance",
        };
        if let Some(mut bal) = store::get::<AccountBalance>(&tx, bucket, &entry.venue_id)? {
            bal.balance_pence = match entry.direction {
                CashDirection::Deposit => bal.balance_pence.saturating_sub(entry.amount_pence).max(0),
                CashDirection::Withdrawal => bal.balance_pence.saturating_add(entry.amount_pence),
            };
            bal.updated_at = Utc::now();
            store::put(&tx, bucket, &entry.venue_id, &bal)?;
        }
    }
    store::remove(&tx, "deposit-entry", clean)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn resolve_bookmaker(db: &Connection, query: &str) -> Result<(String, Book)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_smarkets_betfair_and_matchbook_exchanges() {
        assert_eq!(resolve_exchange("Smarkets").unwrap(), ("smarkets", "Smarkets"));
        assert_eq!(
            resolve_exchange("betfair").unwrap(),
            ("betfair_ex_uk", "Betfair Exchange")
        );
        assert_eq!(
            resolve_exchange("matchbook").unwrap(),
            ("matchbook", "Matchbook")
        );
        assert!(resolve_exchange("unknown_exchange").is_err());
    }
}
