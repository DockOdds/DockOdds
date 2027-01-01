//! ============================================================================
//! Module:      crate::transfer
//! Purpose:     Workspace JSON backup export/import and Bet Log CSV export/import.
//! Details:     Exports portable workspace records (bookmakers, balances,
//!              deposits, daily offers, to-dos, bet clubs, bets, carried ledger
//!              totals, and preferences) while strictly excluding secrets,
//!              passwords, API keys, and cached odds. Imports DockOdds JSON
//!              (merge or atomic full-restore) and RFC-4180 Bet Log CSV files
//!              with deterministic idempotent deduplication.
//! ============================================================================

use std::collections::{BTreeMap, HashMap};

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    books::{self, AccountBalance, Book, Status, WelcomeOffer},
    calculator::{Mode, Prices, calculate, pence},
    clubs::Club,
    daily_offers::{self, DailyCompletion, DailyOffer},
    deposits::{self, DepositEntry},
    football::{self, Sport},
    ledger::{Bet, review::Settlement},
    maintenance,
    server::{Error, Result, Shared},
    settings::{
        self, Exchange, MAX_MATCH_DAYS, MAX_MAX_MATCHES, MAX_MONTHLY_LIMIT, MAX_ODDS_BOUND,
        MIN_MATCH_DAYS, MIN_MAX_MATCHES, MIN_ODDS_BOUND, Settings, Theme, valid_stake,
    },
    store,
    tasks::{self, Offer, Task},
};

/// Canonical format identifier stamped into every DockOdds JSON export file.
pub const EXPORT_FORMAT: &str = "dockodds.export.v1";

/// Maximum request body size accepted by data import endpoints (4 MiB).
pub const MAX_IMPORT_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Maximum records accepted in any single collection during JSON import.
const MAX_RECORDS_PER_SECTION: usize = 10_000;

/// Maximum data rows accepted in a single CSV bet-log import.
const MAX_CSV_ROWS: usize = 10_000;

/// Maximum UTF-8 byte length for any imported record identifier.
const MAX_ID_BYTES: usize = 128;

/// Maximum UTF-8 byte length for event names on CSV import.
const MAX_EVENT_BYTES: usize = 200;

/// Maximum UTF-8 byte length for selection names on CSV import.
const MAX_SELECTION_BYTES: usize = 150;

/// Maximum absolute single-bet profit/loss allowed in CSV import (£10,000,000).
const MAX_NET_POUNDS: f64 = 10_000_000.0;

/// SQLite `records.kind` keys owned by portable workspace export/import.
/// Never includes `secrets.sqlite`, cached odds, quota counters, or ephemeral inbox scans.
const PORTABLE_KINDS: &[&str] = &[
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
    "commission",
];

/// Generic typed `(id, value)` pair used in JSON export bundles.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExportRow<T> {
    pub id: String,
    pub value: T,
}

/// Portable workspace settings snapshot (excludes all secrets and tokens).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ExportSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<maintenance::Config>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sports: Option<Vec<Sport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Value>,
}

/// Complete portable data payload inside a `dockodds.export.v1` JSON archive.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ExportData {
    #[serde(default)]
    pub books: Vec<ExportRow<Book>>,
    #[serde(default)]
    pub book_balances: Vec<ExportRow<AccountBalance>>,
    #[serde(default)]
    pub book_welcome_offers: Vec<ExportRow<WelcomeOffer>>,
    #[serde(default)]
    pub book_daily_offers: Vec<ExportRow<DailyOffer>>,
    #[serde(default)]
    pub daily_offer_logs: Vec<ExportRow<DailyCompletion>>,
    #[serde(default)]
    pub exchange_balances: Vec<ExportRow<AccountBalance>>,
    #[serde(default)]
    pub deposits: Vec<ExportRow<DepositEntry>>,
    #[serde(default)]
    pub tasks: Vec<ExportRow<Task>>,
    #[serde(default)]
    pub clubs: Vec<ExportRow<Club>>,
    #[serde(default)]
    pub club_runs: Vec<ExportRow<bool>>,
    #[serde(default)]
    pub offers: Vec<ExportRow<Offer>>,
    #[serde(default)]
    pub bets: Vec<ExportRow<Bet>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger_carried: Option<Value>,
    #[serde(default)]
    pub compacted_bet_ids: Vec<String>,
    #[serde(default)]
    pub commissions: Vec<ExportRow<f64>>,
    #[serde(default)]
    pub settings: ExportSettings,
}

/// Top-level JSON archive produced by `GET /api/data/export` and consumed by `POST /api/data/import`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExportBundle {
    pub format: String,
    #[serde(default = "Utc::now")]
    pub exported_at: DateTime<Utc>,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub data: ExportData,
}

/// Strategy used when importing a `dockodds.export.v1` JSON archive.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    Merge,
    Replace,
}

#[derive(Debug, Default, Deserialize)]
pub struct ImportQuery {
    #[serde(default)]
    pub mode: ImportMode,
}

/// Summary returned after `POST /api/data/import`.
#[derive(Debug, Serialize)]
pub struct ImportReport {
    pub mode: ImportMode,
    pub books: usize,
    pub book_balances: usize,
    pub book_welcome_offers: usize,
    pub book_daily_offers: usize,
    pub daily_offer_logs: usize,
    pub exchange_balances: usize,
    pub deposits: usize,
    pub tasks: usize,
    pub clubs: usize,
    pub bets: usize,
    pub settings_imported: bool,
    pub total_records: usize,
}

/// Summary returned after `POST /api/data/import/bets-csv`.
#[derive(Debug, Serialize)]
pub struct CsvImportReport {
    pub imported: usize,
    pub updated: usize,
    pub created_books: usize,
    pub total_rows: usize,
}

fn export_rows<T: serde::de::DeserializeOwned>(
    db: &Connection,
    kind: &str,
) -> Result<Vec<ExportRow<T>>> {
    Ok(store::list::<T>(db, kind)?
        .into_iter()
        .map(|row| ExportRow {
            id: row.id,
            value: row.value,
        })
        .collect())
}

fn list_compacted_ids(db: &Connection) -> Result<Vec<String>> {
    store::list_compacted_bets(db)
}

/// Builds a complete portable JSON export bundle from SQLite without reading `secrets.sqlite`.
pub fn build_export_bundle(db: &Connection) -> Result<ExportBundle> {
    let settings = ExportSettings {
        default: store::get::<Settings>(db, "settings", "default")?,
        maintenance: store::get::<maintenance::Config>(db, "settings", "maintenance")?,
        theme: store::get::<Theme>(db, "settings", "theme")?,
        sports: store::get::<Vec<Sport>>(db, "settings", "sports")?,
        placement: store::get::<Value>(db, "settings", "placement")?,
    };
    let data = ExportData {
        books: export_rows(db, "book")?,
        book_balances: export_rows(db, "book-balance")?,
        book_welcome_offers: export_rows(db, "book-welcome")?,
        book_daily_offers: export_rows(db, "book-daily-offer")?,
        daily_offer_logs: export_rows(db, "daily-offer-log")?,
        exchange_balances: export_rows(db, "exchange-balance")?,
        deposits: export_rows(db, "deposit-entry")?,
        tasks: export_rows(db, "task")?,
        clubs: export_rows(db, "club")?,
        club_runs: export_rows(db, "club-run")?,
        offers: export_rows(db, "offer")?,
        bets: export_rows(db, "bet")?,
        ledger_carried: store::get::<Value>(db, "ledger", "carried")?,
        compacted_bet_ids: list_compacted_ids(db)?,
        commissions: export_rows(db, "commission")?,
        settings,
    };
    Ok(ExportBundle {
        format: EXPORT_FORMAT.to_owned(),
        exported_at: Utc::now(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        data,
    })
}

/// HTTP handler for `GET /api/data/export`; downloads a full portable JSON backup.
pub async fn export_json(State(app): State<Shared>) -> Result<Response> {
    let db = app.store.open()?;
    let bundle = build_export_bundle(&db)?;
    let body = serde_json::to_string_pretty(&bundle)?;
    let date = Utc::now().with_timezone(&London).date_naive();
    let disposition = format!("attachment; filename=\"dockodds-export-{date}.json\"");
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.bytes().any(|b| b.is_ascii_control())
}

fn check_section_bounds<T>(rows: &[ExportRow<T>]) -> Result<()> {
    if rows.len() > MAX_RECORDS_PER_SECTION {
        return Err(Error::bad(
            "Import file exceeds the 10,000-record limit per section.",
        ));
    }
    if rows.iter().any(|row| !valid_id(&row.id)) {
        return Err(Error::bad(
            "Every imported record must have a valid identifier up to 128 bytes.",
        ));
    }
    Ok(())
}

fn validate_settings(value: &Settings) -> Result<()> {
    if !valid_stake(value.stake) || !(0.0..100.0).contains(&value.commission) {
        return Err(Error::bad(
            "Imported settings contain an invalid stake or commission.",
        ));
    }
    if !(MIN_MATCH_DAYS..=MAX_MATCH_DAYS).contains(&value.match_days)
        || !(MIN_MAX_MATCHES..=MAX_MAX_MATCHES).contains(&value.max_matches)
    {
        return Err(Error::bad(
            "Imported settings contain out-of-range match window or max matches.",
        ));
    }
    let valid_odds = |v: f64| v.is_finite() && (MIN_ODDS_BOUND..=MAX_ODDS_BOUND).contains(&v);
    for pair in [
        (value.qualifying_min_odds, value.qualifying_max_odds),
        (value.freebet_min_odds, value.freebet_max_odds),
    ] {
        if pair.0.is_some_and(|v| !valid_odds(v)) || pair.1.is_some_and(|v| !valid_odds(v)) {
            return Err(Error::bad("Imported settings contain invalid odds bounds."));
        }
        if pair.0.zip(pair.1).is_some_and(|(lo, hi)| lo > hi) {
            return Err(Error::bad(
                "Imported settings have a minimum odds greater than maximum odds.",
            ));
        }
    }
    if value
        .odds_monthly_limit
        .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
        || value
            .oddspapi_monthly_limit
            .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
        || value
            .propline_daily_limit
            .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
    {
        return Err(Error::bad("Imported monthly API limits are out of range."));
    }
    if !value.ev_qualifying_loss_pct.is_finite()
        || !(0.0..=50.0).contains(&value.ev_qualifying_loss_pct)
        || !value.ev_freebet_snr_pct.is_finite()
        || !(10.0..=100.0).contains(&value.ev_freebet_snr_pct)
        || !value.ev_min_threshold.is_finite()
        || !(-100.0..=1_000.0).contains(&value.ev_min_threshold)
        || !value.default_deposit_amount.is_finite()
        || !(1.0..=10_000.0).contains(&value.default_deposit_amount)
    {
        return Err(Error::bad(
            "Imported settings contain out-of-range EV or deposit defaults.",
        ));
    }
    Ok(())
}

/// Validates and atomically imports a `dockodds.export.v1` bundle inside SQLite.
pub fn apply_import_bundle(
    db: &mut Connection,
    bundle: ExportBundle,
    mode: ImportMode,
) -> Result<ImportReport> {
    if bundle.format != EXPORT_FORMAT {
        return Err(Error::bad(
            "Unsupported export format. Expected format \"dockodds.export.v1\".",
        ));
    }
    let data = bundle.data;
    check_section_bounds(&data.books)?;
    check_section_bounds(&data.book_balances)?;
    check_section_bounds(&data.book_welcome_offers)?;
    check_section_bounds(&data.book_daily_offers)?;
    check_section_bounds(&data.daily_offer_logs)?;
    check_section_bounds(&data.exchange_balances)?;
    check_section_bounds(&data.deposits)?;
    check_section_bounds(&data.tasks)?;
    check_section_bounds(&data.clubs)?;
    check_section_bounds(&data.club_runs)?;
    check_section_bounds(&data.offers)?;
    check_section_bounds(&data.bets)?;
    check_section_bounds(&data.commissions)?;
    if data.compacted_bet_ids.len() > MAX_RECORDS_PER_SECTION
        || data.compacted_bet_ids.iter().any(|id| !valid_id(id))
    {
        return Err(Error::bad(
            "Imported compacted bet IDs are invalid or exceed 10,000 entries.",
        ));
    }

    // Validate typed domain records before opening a write transaction.
    for row in &data.books {
        let name = row.value.name.trim();
        if name.is_empty() || name.len() > 100 || !books::valid_feed(&row.value.feed) {
            return Err(Error::bad("Imported bookmaker record is invalid."));
        }
    }
    let mut clean_daily = Vec::with_capacity(data.book_daily_offers.len());
    for row in data.book_daily_offers {
        clean_daily.push(ExportRow {
            id: row.id,
            value: daily_offers::validate_offer(row.value)?,
        });
    }
    for row in &data.commissions {
        if !row.value.is_finite() || !(0.0..100.0).contains(&row.value) {
            return Err(Error::bad("Imported exchange commission is out of range."));
        }
    }
    if let Some(ref cfg) = data.settings.default {
        validate_settings(cfg)?;
    }
    if let Some(maint) = data.settings.maintenance {
        maintenance::validate_config(maint)?;
    }
    let clean_theme = match data.settings.theme {
        Some(theme) => Some(theme.validated()?),
        None => None,
    };
    let clean_sports = match data.settings.sports {
        Some(sports) => Some(football::validate_and_clean(sports)?),
        None => None,
    };

    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing_external_api_enabled = settings::read(&tx)?.external_api_enabled;

    if mode == ImportMode::Replace {
        for kind in PORTABLE_KINDS {
            let storage_kind = store::scoped_kind(&tx, kind)?;
            tx.execute("DELETE FROM records WHERE kind=?1", [storage_kind])?;
        }
        store::clear_compacted_bets(&tx)?;
    }

    for row in &data.books {
        store::put(&tx, "book", &row.id, &row.value)?;
    }
    for row in &data.book_balances {
        store::put(&tx, "book-balance", &row.id, &row.value)?;
    }
    for row in &data.book_welcome_offers {
        store::put(&tx, "book-welcome", &row.id, &row.value)?;
    }
    for row in &clean_daily {
        store::put(&tx, "book-daily-offer", &row.id, &row.value)?;
    }
    for row in &data.daily_offer_logs {
        store::put(&tx, "daily-offer-log", &row.id, &row.value)?;
    }
    for row in &data.exchange_balances {
        store::put(&tx, "exchange-balance", &row.id, &row.value)?;
    }
    for row in &data.deposits {
        store::put(&tx, "deposit-entry", &row.id, &row.value)?;
    }
    for row in &data.tasks {
        store::put(&tx, "task", &row.id, &row.value)?;
    }
    for row in &data.clubs {
        store::put(&tx, "club", &row.id, &row.value)?;
    }
    for row in &data.club_runs {
        store::put(&tx, "club-run", &row.id, &row.value)?;
    }
    for row in &data.offers {
        store::put(&tx, "offer", &row.id, &row.value)?;
    }
    for row in &data.bets {
        store::put(&tx, "bet", &row.id, &row.value)?;
    }
    if let Some(ref carried) = data.ledger_carried {
        store::put(&tx, "ledger", "carried", carried)?;
    }
    for id in &data.compacted_bet_ids {
        store::insert_compacted_bet(&tx, id)?;
    }
    for row in &data.commissions {
        store::put(&tx, "commission", &row.id, &row.value)?;
    }

    let mut settings_imported = false;
    if let Some(mut cfg) = data.settings.default {
        // Never allow an imported file to silently enable the External REST API.
        cfg.external_api_enabled = existing_external_api_enabled;
        store::put(&tx, "settings", "default", &cfg)?;
        settings_imported = true;
    }
    if let Some(maint) = data.settings.maintenance {
        store::put(&tx, "settings", "maintenance", &maint)?;
        settings_imported = true;
    }
    if let Some(theme) = clean_theme {
        store::put(&tx, "settings", "theme", &theme)?;
        settings_imported = true;
    }
    if let Some(sports) = clean_sports {
        store::put(&tx, "settings", "sports", &sports)?;
        settings_imported = true;
    }
    if let Some(ref placement) = data.settings.placement {
        store::put(&tx, "settings", "placement", placement)?;
        settings_imported = true;
    }

    tx.commit()?;

    let total_records = data.books.len()
        + data.book_balances.len()
        + data.book_welcome_offers.len()
        + clean_daily.len()
        + data.daily_offer_logs.len()
        + data.exchange_balances.len()
        + data.deposits.len()
        + data.tasks.len()
        + data.clubs.len()
        + data.bets.len();

    Ok(ImportReport {
        mode,
        books: data.books.len(),
        book_balances: data.book_balances.len(),
        book_welcome_offers: data.book_welcome_offers.len(),
        book_daily_offers: clean_daily.len(),
        daily_offer_logs: data.daily_offer_logs.len(),
        exchange_balances: data.exchange_balances.len(),
        deposits: data.deposits.len(),
        tasks: data.tasks.len(),
        clubs: data.clubs.len(),
        bets: data.bets.len(),
        settings_imported,
        total_records,
    })
}

/// HTTP handler for `POST /api/data/import?mode=merge|replace`.
pub async fn import_json(
    State(app): State<Shared>,
    Query(query): Query<ImportQuery>,
    Json(bundle): Json<ExportBundle>,
) -> Result<Json<ImportReport>> {
    let mut db = app.store.open()?;
    let report = apply_import_bundle(&mut db, bundle, query.mode)?;
    app.maintenance.notify_updated();
    Ok(Json(report))
}

/// Formats one CSV text cell according to RFC 4180, neutralizing leading spreadsheet formulas.
fn csv_text_cell(raw: &str) -> String {
    let safe = if raw.starts_with(['=', '+', '@', '\t', '\r']) {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// Exports all unarchived logged bets as a standard RFC-4180 CSV spreadsheet.
pub fn build_bets_csv(db: &Connection) -> Result<String> {
    let book_names: HashMap<String, String> = store::list::<Book>(db, "book")?
        .into_iter()
        .map(|row| (row.id, row.value.name))
        .collect();
    let mut bets = store::list::<Bet>(db, "bet")?;
    bets.retain(|row| !row.value.archived);
    bets.sort_by_key(|row| row.value.logged_at);

    let mut out = String::from(
        "id,date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label\r\n",
    );
    for row in bets {
        let bet = row.value;
        let book_label = book_names
            .get(&bet.book)
            .map(String::as_str)
            .unwrap_or(bet.book.as_str());
        let bet_type = match bet.mode {
            Mode::Qualifying => "qualifying",
            Mode::Freebet => "freebet",
            Mode::Boost => "boost",
            Mode::Manual => "manual",
        };
        let stake = bet
            .stake_pounds()
            .map(|v| format!("{v:.2}"))
            .unwrap_or_default();
        let back_odds = bet
            .prices
            .map(|p| format!("{}", p.back))
            .unwrap_or_default();
        let lay_odds = bet.prices.map(|p| format!("{}", p.lay)).unwrap_or_default();
        let exchange = bet.exchange.as_deref().unwrap_or("");
        let commission = bet
            .prices
            .map(|p| format!("{}", p.commission))
            .unwrap_or_default();
        let stake_returned = if bet.is_stake_returned() {
            "true"
        } else {
            "false"
        };
        let (profit, status) = match &bet.settlement {
            Some(settled) => (format!("{:.2}", settled.net_pence as f64 / 100.0), "settled"),
            None if bet.mode == Mode::Manual => (
                bet.expected_pence
                    .map(|p| format!("{:.2}", p as f64 / 100.0))
                    .unwrap_or_default(),
                "settled",
            ),
            None => (
                bet.expected_pence
                    .map(|p| format!("{:.2}", p as f64 / 100.0))
                    .unwrap_or_default(),
                "open",
            ),
        };
        let offer_group = bet.offer_group.as_deref().unwrap_or("");
        let offer_label = bet.offer_label.as_deref().unwrap_or("");

        let line = [
            csv_text_cell(&row.id),
            bet.logged_at.to_rfc3339(),
            csv_text_cell(book_label),
            csv_text_cell(&bet.event),
            csv_text_cell(&bet.selection),
            bet_type.to_owned(),
            stake,
            back_odds,
            lay_odds,
            csv_text_cell(exchange),
            commission,
            stake_returned.to_owned(),
            profit,
            status.to_owned(),
            csv_text_cell(offer_group),
            csv_text_cell(offer_label),
        ]
        .join(",");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    Ok(out)
}

/// HTTP handler for `GET /api/data/export/bets.csv`; downloads the bet log as CSV.
pub async fn export_bets_csv(State(app): State<Shared>) -> Result<Response> {
    let db = app.store.open()?;
    let csv = build_bets_csv(&db)?;
    let date = Utc::now().with_timezone(&London).date_naive();
    let disposition = format!("attachment; filename=\"dockodds-bets-{date}.csv\"");
    let mut response = (StatusCode::OK, csv).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

/// Parses an RFC-4180 CSV document into rows of cell strings (strips optional UTF-8 BOM).
pub fn parse_csv(input: &str) -> Result<Vec<Vec<String>>> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => {
                    in_quotes = true;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|cell| !cell.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|cell| !cell.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                other => field.push(other),
            }
        }
        if rows.len() > MAX_CSV_ROWS + 1 {
            return Err(Error::bad("CSV import is limited to 10,000 bet rows."));
        }
    }
    if in_quotes {
        return Err(Error::bad("CSV file has an unclosed quoted field."));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|cell| !cell.trim().is_empty()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

fn normalise_header(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn parse_money_field(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if matches!(ch, '£' | '€' | '$' | ',' | ' ' | '+') {
            continue;
        }
        cleaned.push(ch);
    }
    // Strip currency prefix letters like "A$" / "C$" / "GBP" if still present.
    let numeric = cleaned
        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
        .trim();
    numeric.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_percent_field(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().trim_end_matches('%').trim();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_date_field(raw: &str) -> Option<(DateTime<Utc>, NaiveDate)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let utc = dt.with_timezone(&Utc);
        let uk_date = utc.with_timezone(&London).date_naive();
        return Some((utc, uk_date));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%d/%m/%Y %H:%M:%S",
        "%d/%m/%Y %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            let utc = London
                .from_local_datetime(&ndt)
                .earliest()
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&ndt));
            return Some((utc, ndt.date()));
        }
    }
    for fmt in ["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y", "%Y/%m/%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(s, fmt) {
            let noon = NaiveTime::from_hms_opt(12, 0, 0).unwrap_or(NaiveTime::MIN);
            let ndt = date.and_time(noon);
            let utc = London
                .from_local_datetime(&ndt)
                .earliest()
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&ndt));
            return Some((utc, date));
        }
    }
    None
}

fn parse_bet_type(raw: &str) -> (Mode, bool) {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains("qual")
        || lower == "normal"
        || lower == "standard"
        || lower == "cash"
    {
        return (Mode::Qualifying, false);
    }
    if lower.contains("free")
        || lower == "snr"
        || lower == "sr"
        || lower.contains("stake returned")
        || lower.contains("stake not returned")
    {
        let sr = lower == "sr"
            || lower.contains("(sr)")
            || (lower.contains("stake returned") && !lower.contains("not returned"));
        return (Mode::Freebet, sr);
    }
    if lower.contains("boost") {
        return (Mode::Boost, false);
    }
    if lower.contains("manual")
        || lower.contains("casino")
        || lower.contains("mug")
        || lower.contains("refund")
        || lower.contains("bonus")
        || lower.contains("other")
    {
        return (Mode::Manual, false);
    }
    (Mode::Qualifying, false)
}

fn parse_bool_field(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "y" | "sr" => Some(true),
        "false" | "0" | "no" | "n" | "snr" => Some(false),
        _ => None,
    }
}

fn parse_exchange(raw: &str, default: Exchange) -> Exchange {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default;
    }
    if let Ok((key, _)) = deposits::resolve_exchange(trimmed) {
        return match key {
            "betfair_ex_uk" => Exchange::BetfairExUk,
            "matchbook" => Exchange::Matchbook,
            _ => Exchange::Smarkets,
        };
    }
    default
}

fn deterministic_bet_id(fingerprint: &str) -> String {
    let digest = Sha256::digest(fingerprint.as_bytes());
    let mut out = String::with_capacity(32);
    for byte in digest.iter().take(16) {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn valid_hex32(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Imports a DockOdds-format Bet Log CSV atomically into SQLite (idempotent on re-import).
pub fn apply_bets_csv(db: &mut Connection, csv_text: &str) -> Result<CsvImportReport> {
    let rows = parse_csv(csv_text)?;
    let Some((header_row, data_rows)) = rows.split_first() else {
        return Err(Error::bad("CSV file is empty."));
    };
    if data_rows.is_empty() {
        return Err(Error::bad("CSV file contains a header row but no bet rows."));
    }
    if data_rows.len() > MAX_CSV_ROWS {
        return Err(Error::bad("CSV import is limited to 10,000 bet rows."));
    }

    let mut cols: HashMap<String, usize> = HashMap::new();
    for (idx, name) in header_row.iter().enumerate() {
        let key = normalise_header(name);
        if !key.is_empty() {
            cols.entry(key).or_insert(idx);
        }
    }
    let find_col = |aliases: &[&str]| -> Option<usize> {
        aliases
            .iter()
            .find_map(|alias| cols.get(*alias).copied())
    };

    let col_id = find_col(&["id", "betid"]);
    let col_date = find_col(&["date", "loggedat", "placedat", "datetime", "timestamp"])
        .ok_or(Error::bad(
            "CSV must include a 'date' column (YYYY-MM-DD, DD/MM/YYYY, or ISO-8601).",
        ))?;
    let col_book = find_col(&["bookmaker", "book", "bookie"]).ok_or(Error::bad(
        "CSV must include a 'bookmaker' (or 'book') column.",
    ))?;
    let col_event = find_col(&["event", "match", "fixture"]);
    let col_selection = find_col(&["selection", "bet", "pick", "outcome"]);
    let col_type = find_col(&["bettype", "mode", "type"]);
    let col_stake = find_col(&["stake", "backstake", "amount"]);
    let col_back = find_col(&["backodds", "back"]);
    let col_lay = find_col(&["layodds", "lay"]);
    let col_exchange = find_col(&["exchange", "layexchange"]);
    let col_commission = find_col(&["commissionpct", "commission", "exchangecommission"]);
    let col_sr = find_col(&["stakereturned", "sr"]);
    let col_profit = find_col(&["profit", "netprofit", "pnl", "net"]);
    let col_status = find_col(&["status", "settled"]);
    let col_offer_group = find_col(&["offergroup", "offerid"]);
    let col_offer_label = find_col(&["offerlabel", "offer", "promo"]);

    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let cfg = settings::read(&tx)?;

    // Build lookup of existing bookmakers by ID, lowercase name, and normalised identity.
    let mut book_by_key: HashMap<String, String> = HashMap::new();
    for row in store::list::<Book>(&tx, "book")? {
        book_by_key.insert(row.id.to_ascii_lowercase(), row.id.clone());
        book_by_key.insert(row.value.name.to_ascii_lowercase(), row.id.clone());
        let ident = books::identity(&row.value.name);
        if !ident.is_empty() {
            book_by_key.insert(ident, row.id.clone());
        }
    }

    let mut created_books = 0usize;
    let mut imported = 0usize;
    let mut updated = 0usize;
    let mut seen_fingerprints: HashMap<String, usize> = HashMap::new();

    for cells in data_rows {
        let cell = |idx: Option<usize>| -> &str {
            idx.and_then(|i| cells.get(i))
                .map(String::as_str)
                .unwrap_or("")
                .trim()
        };

        let (logged_at, date) = parse_date_field(cell(Some(col_date))).ok_or(Error::bad(
            "Invalid date in CSV row. Use YYYY-MM-DD, DD/MM/YYYY, or ISO-8601.",
        ))?;

        let raw_book = cell(Some(col_book));
        let book_id = if raw_book.is_empty() {
            String::new()
        } else {
            let lower = raw_book.to_ascii_lowercase();
            let ident = books::identity(raw_book);
            if let Some(existing) = book_by_key
                .get(&lower)
                .or_else(|| book_by_key.get(&ident))
                .cloned()
            {
                existing
            } else {
                if raw_book.len() > 100 || ident.is_empty() {
                    return Err(Error::bad("CSV contains an invalid bookmaker name."));
                }
                let new_book = Book {
                    name: raw_book.to_owned(),
                    feed: String::new(),
                    status: Status::Known,
                    related_to: None,
                    details: BTreeMap::new(),
                };
                store::put(&tx, "book", &ident, &new_book)?;
                book_by_key.insert(ident.clone(), ident.clone());
                book_by_key.insert(lower, ident.clone());
                created_books = created_books.saturating_add(1);
                ident
            }
        };

        let event = cell(col_event);
        let selection = cell(col_selection);
        if event.len() > MAX_EVENT_BYTES || selection.len() > MAX_SELECTION_BYTES {
            return Err(Error::bad(
                "CSV event (max 200 chars) or selection (max 150 chars) is too long.",
            ));
        }

        let (mode, inferred_sr) = parse_bet_type(cell(col_type));
        let stake_returned =
            mode == Mode::Freebet && parse_bool_field(cell(col_sr)).unwrap_or(inferred_sr);
        let exchange = parse_exchange(cell(col_exchange), cfg.exchange);
        let commission = parse_percent_field(cell(col_commission))
            .unwrap_or_else(|| exchange.default_commission());
        if !(0.0..100.0).contains(&commission) {
            return Err(Error::bad("CSV commission_pct must be between 0 and 99.99."));
        }

        let stake = parse_money_field(cell(col_stake));
        let back = parse_money_field(cell(col_back));
        let lay = parse_money_field(cell(col_lay));
        let profit = parse_money_field(cell(col_profit));

        if let Some(p) = profit
            && p.abs() > MAX_NET_POUNDS
        {
            return Err(Error::bad("CSV profit value is out of range."));
        }

        let prices = match (stake, back, lay) {
            (Some(s), Some(b), Some(l)) if mode != Mode::Manual => {
                if !valid_stake(s) || !(1.0001..=10_000.0).contains(&b) || !(1.0001..=10_000.0).contains(&l) {
                    return Err(Error::bad(
                        "CSV stake (0.01..=10000) or back/lay odds (1.0001..=10000) out of range.",
                    ));
                }
                Some(Prices {
                    back: b,
                    lay: l,
                    stake: s,
                    mode,
                    stake_returned,
                    commission,
                    boost_pct: 0.0,
                })
            }
            _ => None,
        };

        let calculated_pence = match prices {
            Some(p) => Some(calculate(p)?.expected_pence),
            None => None,
        };

        let status_raw = cell(col_status).to_ascii_lowercase();
        let is_open = status_raw == "open"
            || status_raw == "unsettled"
            || status_raw == "pending"
            || (status_raw.is_empty() && profit.is_none() && mode != Mode::Manual);

        let (expected_pence, settlement) = if is_open {
            let est = profit.map(pence).or(calculated_pence);
            (est, None)
        } else {
            let net_p = profit
                .map(pence)
                .or(calculated_pence)
                .ok_or(Error::bad(
                    "Settled CSV rows must provide either 'profit' or valid stake/back_odds/lay_odds.",
                ))?;
            (
                calculated_pence.or(Some(net_p)),
                Some(Settlement::auto(net_p, date)),
            )
        };

        let offer_group = tasks::normalise_offer_group(Some(cell(col_offer_group)))?;
        let offer_label = tasks::normalise_offer_label(Some(cell(col_offer_label)))?;

        let raw_id = cell(col_id);
        let bet_id = if valid_hex32(raw_id) {
            raw_id.to_ascii_lowercase()
        } else {
            let base_fp = format!(
                "{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
                logged_at.to_rfc3339(),
                book_id,
                event,
                selection,
                mode,
                stake.map(pence),
                back,
                lay,
                profit.map(pence)
            );
            let occ = seen_fingerprints.entry(base_fp.clone()).or_insert(0);
            let count = *occ;
            *occ = occ.saturating_add(1);
            deterministic_bet_id(&format!("{base_fp}#{count}"))
        };

        let existed = store::get::<Bet>(&tx, "bet", &bet_id)?.is_some();
        let bet = Bet {
            book: book_id,
            event: event.to_owned(),
            selection: selection.to_owned(),
            mode,
            logged_at,
            expected_pence,
            prices,
            exchange: Some(exchange.key().to_owned()),
            task_id: None,
            club_id: None,
            archived: false,
            fixture: None,
            offer_id: None,
            offer_group,
            offer_label,
            task_title: None,
            settlement,
            hidden_from_overall: false,
            details: BTreeMap::new(),
        };
        store::put(&tx, "bet", &bet_id, &bet)?;
        if existed {
            updated = updated.saturating_add(1);
        } else {
            imported = imported.saturating_add(1);
        }
    }

    tx.commit()?;
    Ok(CsvImportReport {
        imported,
        updated,
        created_books,
        total_rows: data_rows.len(),
    })
}

/// HTTP handler for `POST /api/data/import/bets-csv`; imports DockOdds Bet Log CSV text.
pub async fn import_bets_csv(
    State(app): State<Shared>,
    body: String,
) -> Result<Json<CsvImportReport>> {
    if body.len() > MAX_IMPORT_BODY_BYTES {
        return Err(Error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Import file exceeds the 4 MiB limit.",
        ));
    }
    let mut db = app.store.open()?;
    let report = apply_bets_csv(&mut db, &body)?;
    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn parses_rfc4180_csv_with_quotes_commas_and_bom() {
        let raw = "\u{feff}date,bookmaker,event,selection,profit\r\n\
                   2026-12-20,Sky Bet,\"Arsenal, FC v Chelsea\",\"Arsenal \"\"Win\"\"\",£7.52\r\n";
        let rows = parse_csv(raw).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "date");
        assert_eq!(rows[1][1], "Sky Bet");
        assert_eq!(rows[1][2], "Arsenal, FC v Chelsea");
        assert_eq!(rows[1][3], "Arsenal \"Win\"");
        assert_eq!(rows[1][4], "£7.52");
    }

    #[test]
    fn parses_dates_money_and_bet_types() {
        assert!(parse_date_field("2026-12-20").is_some());
        assert!(parse_date_field("20/12/2026").is_some());
        assert!(parse_date_field("2026-12-20T14:30:00Z").is_some());
        assert_eq!(parse_money_field("£12.50"), Some(12.5));
        assert_eq!(parse_money_field("-£0.45"), Some(-0.45));
        assert_eq!(parse_money_field("+$8.10"), Some(8.1));
        assert_eq!(parse_bet_type("Qualifying"), (Mode::Qualifying, false));
        assert_eq!(parse_bet_type("Free Bet (SNR)"), (Mode::Freebet, false));
        assert_eq!(parse_bet_type("Free Bet (SR)"), (Mode::Freebet, true));
        assert_eq!(parse_bet_type("Manual"), (Mode::Manual, false));
    }

    #[test]
    fn csv_import_is_idempotent_and_roundtrips_through_csv_export() {
        let dir = std::env::temp_dir().join(format!("dockodds-transfer-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let mut db = store.open().unwrap();

        let csv = "\
date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label
20/12/2026,Sky Bet,Arsenal v Chelsea,Arsenal,Qualifying,£10.00,2.0,2.04,Smarkets,2%,false,-£0.39,settled,sky-wk1,Sky Bet Club
21/12/2026,Sky Bet,Liverpool v Spurs,Liverpool,Free Bet (SNR),£5.00,5.0,5.2,Betfair Exchange,5%,false,,settled,sky-wk1,Sky Bet Club
";
        let first = apply_bets_csv(&mut db, csv).unwrap();
        assert_eq!(first.imported, 2);
        assert_eq!(first.updated, 0);
        assert_eq!(first.created_books, 1);

        // Re-importing the exact same CSV updates deterministically with zero duplicates.
        let second = apply_bets_csv(&mut db, csv).unwrap();
        assert_eq!(second.imported, 0);
        assert_eq!(second.updated, 2);
        assert_eq!(second.created_books, 0);

        let exported = build_bets_csv(&db).unwrap();
        assert!(exported.contains("Sky Bet,Arsenal v Chelsea,Arsenal,qualifying,10.00,2,2.04,smarkets,2,false,-0.39,settled,sky-wk1,Sky Bet Club"));
        assert!(exported.contains("Sky Bet,Liverpool v Spurs,Liverpool,freebet,5.00,5,5.2,betfair_ex_uk,5,false,"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn json_export_and_import_preserve_records_and_never_escalate_external_api() {
        let dir1 = std::env::temp_dir().join(format!("dockodds-exp-{}", store::id()));
        let dir2 = std::env::temp_dir().join(format!("dockodds-imp-{}", store::id()));
        let store1 = Store::new(&dir1).unwrap();
        let store2 = Store::new(&dir2).unwrap();

        {
            let db1 = store1.open().unwrap();
            store::put(
                &db1,
                "book",
                "coral",
                &Book {
                    name: "Coral".into(),
                    feed: "coral".into(),
                    status: Status::Known,
                    related_to: None,
                    details: BTreeMap::new(),
                },
            )
            .unwrap();
            let mut cfg = Settings::default();
            cfg.stake = 25.0;
            cfg.external_api_enabled = true;
            store::put(&db1, "settings", "default", &cfg).unwrap();
        }

        let bundle = build_export_bundle(&store1.open().unwrap()).unwrap();
        assert_eq!(bundle.format, EXPORT_FORMAT);
        assert_eq!(bundle.data.books.len(), 1);

        let mut db2 = store2.open().unwrap();
        let report = apply_import_bundle(&mut db2, bundle, ImportMode::Replace).unwrap();
        assert_eq!(report.books, 1);
        assert!(report.settings_imported);
        let imported_cfg = settings::read(&db2).unwrap();
        assert_eq!(imported_cfg.stake, 25.0);
        // External API flag stays false on target workspace.
        assert!(!imported_cfg.external_api_enabled);

        let _ = std::fs::remove_dir_all(dir1);
        let _ = std::fs::remove_dir_all(dir2);
    }
}
