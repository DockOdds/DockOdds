//! ============================================================================
//! Module:      crate::gmail
//! Purpose:     IMAP email scanner for bookmaker reload offers (singles & accas).
//! Details:     Stores IMAP email and App Password privately in `secrets.sqlite`,
//!              scans recent mailbox messages over TLS (read-only `EXAMINE`),
//!              filters for singles/accas while rejecting bet builders and casino
//!              noise, extracts qualifying conditions + free-bet rewards, supports
//!              automatic or one-click To-do ingestion, and moves processed emails
//!              to Trash/Bin over IMAP write access (`SELECT`).
//! ============================================================================

mod encoding;
mod imap;
pub mod parser;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use rusqlite::{Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books::{self, Book},
    calculator::Mode,
    gmail::{
        imap::Credentials,
        parser::{FilterRules, extract_offers_from_email},
    },
    server::{Error, Result, Shared},
    settings::valid_stake,
    store,
    tasks::{self, AccaRules, Filters, Format, Plan, Task},
};

/// Default Gmail IMAP server hostname.
const DEFAULT_IMAP_HOST: &str = "imap.gmail.com";
/// Default IMAPS TLS port.
const DEFAULT_IMAP_PORT: u16 = 993;
/// Default mailbox folder scanned in read-only mode.
const DEFAULT_MAILBOX: &str = "INBOX";
/// Maximum number of custom offer keywords a user may configure.
const MAX_KEYWORDS: usize = 40;
/// Maximum byte length of a single keyword phrase.
const MAX_KEYWORD_BYTES: usize = 64;
/// Maximum messages fetched in a single IMAP scan.
const MAX_SCAN_MESSAGES: u16 = 100;
/// Maximum lookback days for an IMAP scan.
const MAX_LOOKBACK_DAYS: u16 = 90;

const SECRET_IMAP_EMAIL: &str = "imap-email";
const SECRET_IMAP_PASSWORD: &str = "imap-password";

// Legacy Google OAuth keys cleaned up when the user resets email credentials.
const LEGACY_OAUTH_SECRETS: [&str; 6] = [
    "gmail-client-id",
    "gmail-client-secret",
    "gmail-refresh-token",
    "gmail-access-token",
    "gmail-access-expiry",
    "gmail-account-email",
];

/// Runtime handle controlling whether IMAP connects over TLS (`true` in production).
#[derive(Clone, Debug)]
pub struct Gmail {
    use_tls: bool,
}

impl Gmail {
    /// Creates a production IMAP scanner requiring TLS.
    pub fn new() -> Self {
        Self { use_tls: true }
    }

    /// Creates a plaintext-capable handle for local loopback mock IMAP tests only.
    #[cfg(test)]
    pub fn plaintext_for_tests() -> Self {
        Self { use_tls: false }
    }
}

impl Default for Gmail {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub host: String,
    pub port: u16,
    pub mailbox: String,
    pub keywords: Vec<String>,
    pub lookback_days: u16,
    pub max_messages: u16,
    pub filters: FilterRules,
    pub auto_add_todos: bool,
    pub delete_after_add: bool,
    pub last_scan_at: Option<DateTime<Utc>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: None,
            host: DEFAULT_IMAP_HOST.into(),
            port: DEFAULT_IMAP_PORT,
            mailbox: DEFAULT_MAILBOX.into(),
            keywords: default_keywords(),
            lookback_days: 7,
            max_messages: 50,
            filters: FilterRules::default(),
            auto_add_todos: false,
            delete_after_add: false,
            last_scan_at: None,
        }
    }
}

fn default_keywords() -> Vec<String> {
    [
        "free bet",
        "free bets",
        "reload",
        "bet & get",
        "bet and get",
        "bet club",
        "acca",
        "accumulator",
        "money back",
        "risk free",
        "bonus bet",
        "refund as a free bet",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn default_one_bet() -> u8 {
    1
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OfferHit {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_offer_count: Option<u8>,
    pub subject: String,
    pub from: String,
    pub received_at: DateTime<Utc>,
    pub snippet: String,
    pub matched_keywords: Vec<String>,
    pub detected_book: Option<String>,
    pub detected_book_name: Option<String>,
    #[serde(default)]
    pub qualifying_count: u8,
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub qualifying_format: Format,
    #[serde(default)]
    pub qualifying_acca: Option<AccaRules>,
    pub min_odds: Option<f64>,
    #[serde(default = "default_one_bet")]
    pub free_count: u8,
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub reward_format: Format,
    #[serde(default)]
    pub reward_acca: Option<AccaRules>,
    #[serde(default)]
    pub reward_min_odds: Option<f64>,
    #[serde(default)]
    pub free_stake_returned: bool,
    #[serde(default)]
    pub score: u8,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub added_task_id: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub ev: Option<crate::ev::OfferEv>,
}

#[derive(Debug, Serialize)]
pub struct StatusReport {
    pub enabled: bool,
    pub configured: bool,
    pub email: Option<String>,
    pub has_password: bool,
    pub host: String,
    pub port: u16,
    pub mailbox: String,
    pub config: Config,
    pub offers: Vec<OfferHit>,
}

#[derive(Debug, Deserialize)]
pub struct EnabledInput {
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct ImapCredentialsInput {
    pub email: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub mailbox: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ConfigInput {
    pub keywords: Vec<String>,
    pub lookback_days: u16,
    pub max_messages: u16,
    #[serde(default)]
    pub filters: Option<FilterRules>,
    #[serde(default)]
    pub auto_add_todos: Option<bool>,
    #[serde(default)]
    pub delete_after_add: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub scanned: usize,
    pub matched: usize,
    pub new_offers: usize,
    pub auto_added_offers: usize,
    pub auto_added_tasks: usize,
    pub deleted_emails: usize,
    pub skipped_bet_builder: usize,
    pub skipped_non_sports: usize,
    pub skipped_format: usize,
    pub skipped_negative_ev: usize,
    pub offers: Vec<OfferHit>,
}

#[derive(Debug, Deserialize)]
pub struct AddTodoInput {
    pub book: String,
    #[serde(default)]
    pub qualifying_count: Option<u8>,
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub qualifying_format: Option<Format>,
    #[serde(default)]
    pub qualifying_acca: Option<AccaRules>,
    #[serde(default)]
    pub free_count: Option<u8>,
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub reward_format: Option<Format>,
    #[serde(default)]
    pub reward_acca: Option<AccaRules>,
    pub min_back: Option<f64>,
    #[serde(default)]
    pub reward_min_back: Option<f64>,
    #[serde(default)]
    pub free_stake_returned: Option<bool>,
    #[serde(default)]
    pub delete_email: bool,
}

fn read_config(db: &rusqlite::Connection) -> Result<Config> {
    let mut cfg = store::get::<Config>(db, "settings", "gmail")?.unwrap_or_default();
    if cfg.host.trim().is_empty() {
        cfg.host = DEFAULT_IMAP_HOST.into();
    }
    if cfg.port == 0 {
        cfg.port = DEFAULT_IMAP_PORT;
    }
    if cfg.mailbox.trim().is_empty() {
        cfg.mailbox = DEFAULT_MAILBOX.into();
    }
    Ok(cfg)
}

fn read_imap_credentials(app: &Shared, cfg: &Config) -> Result<Option<Credentials>> {
    let email = app
        .secrets
        .get(SECRET_IMAP_EMAIL)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let password = app
        .secrets
        .get(SECRET_IMAP_PASSWORD)?
        .filter(|s| !s.is_empty());
    match (email, password) {
        (Some(email), Some(password)) => Ok(Some(Credentials {
            host: cfg.host.clone(),
            port: cfg.port,
            email,
            password,
            mailbox: cfg.mailbox.clone(),
            use_tls: app.gmail.use_tls,
        })),
        _ => Ok(None),
    }
}

fn attach_offer_ev(rates: &crate::ev::HistoricalRates, hit: &mut OfferHit) {
    let qual_count = if hit.qualifying_count > 0 {
        hit.qualifying_count.min(5)
    } else if hit.qualifying_stake.is_some() {
        1
    } else {
        0
    };
    let free_count = hit.free_count.clamp(1, 5);
    hit.ev = Some(crate::ev::evaluate_batch(
        rates,
        qual_count,
        hit.qualifying_stake,
        hit.qualifying_format,
        free_count,
        hit.free_stake,
        hit.reward_format,
        hit.free_stake_returned,
    ));
}

fn list_active_offers(db: &rusqlite::Connection) -> Result<Vec<OfferHit>> {
    let rates = crate::ev::HistoricalRates::load(db)?;
    let mut offers: Vec<OfferHit> = store::list::<OfferHit>(db, "gmail-offer")?
        .into_iter()
        .map(|row| {
            let mut hit = row.value;
            attach_offer_ev(&rates, &mut hit);
            hit
        })
        .filter(|offer| !offer.dismissed)
        .collect();
    offers.sort_by_key(|offer| std::cmp::Reverse(offer.received_at));
    offers.truncate(100);
    Ok(offers)
}

fn valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
}

fn normalise_app_password(host: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if host.eq_ignore_ascii_case("imap.gmail.com") {
        let compact: String = trimmed.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if compact.len() == 16 && compact.bytes().all(|b| b.is_ascii_alphabetic()) {
            return compact;
        }
    }
    trimmed.to_owned()
}

/// Returns whether the optional Email offer scanner is currently opted-in.
/// Defaults to `false` on fresh installs, or `true` if IMAP credentials are already saved and not explicitly disabled.
pub fn is_enabled(app: &Shared, db: &rusqlite::Connection) -> Result<bool> {
    let cfg = read_config(db)?;
    let configured = read_imap_credentials(app, &cfg)?.is_some();
    Ok(cfg.enabled.unwrap_or(configured))
}

/// HTTP handler for `PUT /api/gmail/enabled`; turns the optional Email offer scanner on or off.
pub async fn set_enabled(
    State(app): State<Shared>,
    Json(input): Json<EnabledInput>,
) -> Result<Json<serde_json::Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut cfg = read_config(&tx)?;
    cfg.enabled = Some(input.enabled);
    store::put(&tx, "settings", "gmail", &cfg)?;
    tx.commit()?;
    Ok(Json(serde_json::json!({ "enabled": input.enabled })))
}

/// HTTP handler for `GET /api/gmail`; returns IMAP configuration status, filters, and detected offers.
pub async fn status(State(app): State<Shared>) -> Result<Json<StatusReport>> {
    let email = app
        .secrets
        .get(SECRET_IMAP_EMAIL)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let has_password = app
        .secrets
        .get(SECRET_IMAP_PASSWORD)?
        .is_some_and(|s| !s.is_empty());
    let db = app.store.open()?;
    let config = read_config(&db)?;
    let configured = email.is_some() && has_password;
    let enabled = config.enabled.unwrap_or(configured);
    let offers = list_active_offers(&db)?;
    Ok(Json(StatusReport {
        enabled,
        configured,
        email,
        has_password,
        host: config.host.clone(),
        port: config.port,
        mailbox: config.mailbox.clone(),
        config,
        offers,
    }))
}

/// HTTP handler for `PUT /api/gmail/imap`; saves IMAP host/mailbox settings and stores email + App Password privately.
pub async fn save_imap(
    State(app): State<Shared>,
    Json(input): Json<ImapCredentialsInput>,
) -> Result<StatusCode> {
    let email = input.email.trim();
    if email.is_empty()
        || email.len() > 254
        || !email.contains('@')
        || email
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
    {
        return Err(Error::bad("Enter a valid email address."));
    }
    let host = input
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_IMAP_HOST);
    if !valid_hostname(host) {
        return Err(Error::bad(
            "Enter a valid IMAP server hostname (e.g. imap.gmail.com).",
        ));
    }
    let port = input.port.unwrap_or(DEFAULT_IMAP_PORT);
    if port == 0 {
        return Err(Error::bad("Enter an IMAP port between 1 and 65535."));
    }
    let mailbox = input
        .mailbox
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_MAILBOX);
    if mailbox.len() > 64 || mailbox.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Error::bad("Enter a valid mailbox folder name (e.g. INBOX)."));
    }

    let existing_password = app.secrets.get(SECRET_IMAP_PASSWORD)?;
    let password = normalise_app_password(host, &input.password);
    if password.is_empty() && existing_password.as_deref().unwrap_or("").is_empty() {
        return Err(Error::bad("Enter your IMAP App Password."));
    }
    if password.len() > 256 || password.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Error::bad("App Password is invalid or too long."));
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut cfg = read_config(&tx)?;
    cfg.enabled = Some(true);
    cfg.host = host.to_owned();
    cfg.port = port;
    cfg.mailbox = mailbox.to_owned();
    store::put(&tx, "settings", "gmail", &cfg)?;
    tx.commit()?;

    app.secrets.save(SECRET_IMAP_EMAIL, Some(email))?;
    if !password.is_empty() {
        app.secrets.save(SECRET_IMAP_PASSWORD, Some(&password))?;
    }
    for legacy in LEGACY_OAUTH_SECRETS {
        let _ = app.secrets.save(legacy, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `DELETE /api/gmail/imap`; removes stored IMAP email and App Password from the private vault.
pub async fn remove_imap(State(app): State<Shared>) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut cfg = read_config(&tx)?;
    cfg.enabled = Some(false);
    store::put(&tx, "settings", "gmail", &cfg)?;
    tx.commit()?;
    app.secrets.save(SECRET_IMAP_EMAIL, None)?;
    app.secrets.save(SECRET_IMAP_PASSWORD, None)?;
    for legacy in LEGACY_OAUTH_SECRETS {
        let _ = app.secrets.save(legacy, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `POST /api/gmail/test`; verifies IMAP TLS login and mailbox access.
pub async fn test_connection(State(app): State<Shared>) -> Result<Json<serde_json::Value>> {
    let config = {
        let db = app.store.open()?;
        read_config(&db)?
    };
    let creds = read_imap_credentials(&app, &config)?.ok_or_else(|| {
        Error::bad("Save your email address and IMAP App Password in Settings first.")
    })?;
    imap::test_connection(&creds).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!(
            "Connected to {} as {} ({}).",
            creds.host, creds.email, creds.mailbox
        )
    })))
}

/// HTTP handler for `PUT /api/gmail/config`; updates keyword list, format filters, and automation rules.
pub async fn save_config(
    State(app): State<Shared>,
    Json(input): Json<ConfigInput>,
) -> Result<Json<Config>> {
    if !(1..=MAX_LOOKBACK_DAYS).contains(&input.lookback_days) {
        return Err(Error::bad("Lookback window must be between 1 and 90 days."));
    }
    if !(5..=MAX_SCAN_MESSAGES).contains(&input.max_messages) {
        return Err(Error::bad("Max emails per scan must be between 5 and 100."));
    }
    let mut cleaned = Vec::new();
    for raw in input.keywords {
        let kw = raw.trim();
        if kw.is_empty() {
            continue;
        }
        if kw.len() > MAX_KEYWORD_BYTES {
            return Err(Error::bad("Keep each keyword phrase under 64 characters."));
        }
        if !cleaned
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(kw))
        {
            cleaned.push(kw.to_owned());
        }
        if cleaned.len() >= MAX_KEYWORDS {
            break;
        }
    }
    if cleaned.is_empty() {
        return Err(Error::bad("Add at least one reload offer keyword to scan for."));
    }
    if let Some(ref filters) = input.filters
        && !filters.allow_singles
        && !filters.allow_accas
    {
        return Err(Error::bad("Enable at least Singles or Accas in offer filters."));
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut current = read_config(&tx)?;
    current.keywords = cleaned;
    current.lookback_days = input.lookback_days;
    current.max_messages = input.max_messages;
    if let Some(filters) = input.filters {
        current.filters = filters;
    }
    if let Some(auto_add) = input.auto_add_todos {
        current.auto_add_todos = auto_add;
    }
    if let Some(delete_after) = input.delete_after_add {
        current.delete_after_add = delete_after;
    }
    store::put(&tx, "settings", "gmail", &current)?;
    tx.commit()?;
    Ok(Json(current))
}

struct PlannedTodoBatch {
    book: String,
    qual_count: u8,
    qual_stake: Option<f64>,
    qual_format: Format,
    qual_acca: Option<AccaRules>,
    qual_min_back: Option<f64>,
    free_count: u8,
    free_stake: Option<f64>,
    reward_format: Format,
    reward_acca: Option<AccaRules>,
    reward_min_back: Option<f64>,
    free_stake_returned: bool,
}

fn insert_offer_todos(
    tx: &Transaction<'_>,
    hit: &OfferHit,
    spec: &PlannedTodoBatch,
) -> Result<(Option<String>, usize)> {
    let total = u16::from(spec.qual_count) + u16::from(spec.free_count);
    if total == 0 || total > 10 {
        return Err(Error::bad("Choose between 1 and 10 bets to add."));
    }
    if spec.qual_count > 0 && spec.qual_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad(
            "Enter a positive qualifying stake up to £10,000.",
        ));
    }
    if spec.free_count > 0 && spec.free_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive free bet stake up to £10,000."));
    }
    if let Some(acca) = spec.qual_acca {
        acca.validate()?;
    }
    if let Some(acca) = spec.reward_acca {
        acca.validate()?;
    }

    books::active(tx, &spec.book)?;

    let note = truncate_chars(&format!("From Email ({}): {}", hit.from, hit.snippet), 3_500);
    let mixed_formats = spec.qual_count > 0
        && spec.free_count > 0
        && spec.qual_format != spec.reward_format;

    let offer_group = if spec.qual_count > 0 && spec.free_count > 0 {
        Some(if hit.added_task_id.is_none() {
            format!("email-{}", hit.message_id)
        } else {
            store::id()
        })
    } else {
        None
    };
    let offer_label = offer_group.as_ref().map(|_| hit.subject.clone());

    let mut first_id = None;
    let mut created = 0usize;

    let qual_plan = Plan {
        filters: Filters {
            min_back: if spec.qual_format == Format::Single {
                spec.qual_min_back.filter(|v| (1.01..=10_000.0).contains(v))
            } else {
                None
            },
            ..Filters::default()
        },
        free_stake_returned: false,
        ..Plan::default()
    };
    for i in 1..=spec.qual_count {
        let task = Task {
            book: spec.book.clone(),
            title: tasks::batch_title(&hit.subject, Mode::Qualifying, i, spec.qual_count, total),
            mode: Mode::Qualifying,
            stake: spec.qual_stake,
            format: spec.qual_format,
            acca: if spec.qual_format == Format::Accumulator {
                spec.qual_acca
            } else {
                None
            },
            mixed_formats,
            note: note.clone(),
            plan: qual_plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let task_id = store::id();
        store::put(tx, "task", &task_id, &task)?;
        if first_id.is_none() {
            first_id = Some(task_id);
        }
        created += 1;
    }

    let reward_plan = Plan {
        filters: Filters {
            min_back: if spec.reward_format == Format::Single {
                spec.reward_min_back
                    .filter(|v| (1.01..=10_000.0).contains(v))
            } else {
                None
            },
            ..Filters::default()
        },
        free_stake_returned: spec.free_stake_returned,
        ..Plan::default()
    };
    for i in 1..=spec.free_count {
        let task = Task {
            book: spec.book.clone(),
            title: tasks::batch_title(&hit.subject, Mode::Freebet, i, spec.free_count, total),
            mode: Mode::Freebet,
            stake: spec.free_stake,
            format: spec.reward_format,
            acca: if spec.reward_format == Format::Accumulator {
                spec.reward_acca
            } else {
                None
            },
            mixed_formats,
            note: note.clone(),
            plan: reward_plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let task_id = store::id();
        store::put(tx, "task", &task_id, &task)?;
        if first_id.is_none() {
            first_id = Some(task_id);
        }
        created += 1;
    }

    Ok((first_id, created))
}

fn batch_from_hit(book: String, hit: &OfferHit) -> PlannedTodoBatch {
    let qual_count = if hit.qualifying_count > 0 {
        hit.qualifying_count.min(5)
    } else if hit.qualifying_stake.is_some() {
        1
    } else {
        0
    };
    let free_count = hit.free_count.clamp(1, 5);
    PlannedTodoBatch {
        book,
        qual_count,
        qual_stake: hit.qualifying_stake,
        qual_format: hit.qualifying_format,
        qual_acca: hit.qualifying_acca,
        qual_min_back: hit.min_odds,
        free_count,
        free_stake: hit.free_stake,
        reward_format: hit.reward_format,
        reward_acca: hit.reward_acca,
        reward_min_back: hit.reward_min_odds,
        free_stake_returned: hit.free_stake_returned,
    }
}

/// HTTP handler for `POST /api/gmail/scan`; scans IMAP emails, applies reload/acca/single filters, and optionally auto-ingests To-dos.
pub async fn scan(State(app): State<Shared>) -> Result<Json<ScanReport>> {
    let (config, books, enabled) = {
        let db = app.store.open()?;
        (
            read_config(&db)?,
            store::list::<Book>(&db, "book")?,
            is_enabled(&app, &db)?,
        )
    };
    if !enabled {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Email offer scanner is disabled. Enable it in Settings → Email (IMAP).",
        ));
    }
    let creds = read_imap_credentials(&app, &config)?.ok_or_else(|| {
        Error::bad("Save your email address and IMAP App Password in Settings first.")
    })?;

    let fetched = imap::fetch_recent(&creds, config.lookback_days, config.max_messages).await?;
    let scanned = fetched.len();

    let scanned_uids: Vec<String> = fetched.iter().map(|m| m.uid.clone()).collect();
    let mut parsed_hits = Vec::new();
    let mut skipped_bet_builder = 0usize;
    let mut skipped_non_sports = 0usize;
    let mut skipped_format = 0usize;

    for msg in fetched {
        let extracted = extract_offers_from_email(
            &msg.from,
            &msg.subject,
            &msg.body,
            &config.keywords,
            &books,
            &config.filters,
        );
        skipped_bet_builder += extracted.skipped_bet_builder;
        skipped_non_sports += extracted.skipped_non_sports;
        skipped_format += extracted.skipped_format;

        let total_in_email = extracted.offers.len();
        for (idx, item) in extracted.offers.into_iter().enumerate() {
            let parsed = item.offer;
            let hit_id = if idx == 0 {
                msg.uid.clone()
            } else {
                format!("{}-{}", msg.uid, idx + 1)
            };
            let fallback_subject = if msg.subject.is_empty() {
                "(No subject)"
            } else {
                &msg.subject
            };
            let title = if item.title.is_empty() {
                fallback_subject.to_owned()
            } else {
                item.title
            };
            let snippet = if item.snippet.is_empty() {
                msg.snippet.clone()
            } else {
                item.snippet
            };
            parsed_hits.push(OfferHit {
                message_id: hit_id,
                email_uid: Some(msg.uid.clone()),
                offer_index: (total_in_email > 1).then_some((idx + 1).min(u8::MAX as usize) as u8),
                email_offer_count: (total_in_email > 1)
                    .then_some(total_in_email.min(u8::MAX as usize) as u8),
                subject: truncate_chars(&title, 200),
                from: truncate_chars(&msg.from, 160),
                received_at: msg.received_at,
                snippet: truncate_chars(&snippet, 240),
                matched_keywords: parsed.matched_keywords,
                detected_book: parsed.detected_book,
                detected_book_name: parsed.detected_book_name,
                qualifying_count: parsed.qualifying_count,
                qualifying_stake: parsed.qualifying_stake,
                qualifying_format: parsed.qualifying_format,
                qualifying_acca: parsed.qualifying_acca,
                min_odds: parsed.min_odds,
                free_count: parsed.free_count,
                free_stake: parsed.free_stake,
                reward_format: parsed.reward_format,
                reward_acca: parsed.reward_acca,
                reward_min_odds: parsed.reward_min_odds,
                free_stake_returned: parsed.free_stake_returned,
                score: parsed.score,
                dismissed: false,
                added_task_id: None,
                ev: None,
            });
        }
    }

    let (new_offers, auto_added_offers, auto_added_tasks, skipped_negative_ev, to_delete_ids) = {
        let mut db = app.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rates = crate::ev::HistoricalRates::load(&tx)?;
        let mut new_offers = 0usize;
        let mut auto_added_offers = 0usize;
        let mut auto_added_tasks = 0usize;
        let mut skipped_negative_ev = 0usize;
        let mut to_delete_ids = Vec::new();

        let fresh_ids: std::collections::HashSet<String> = parsed_hits
            .iter()
            .map(|h| h.message_id.clone())
            .collect();
        for mut hit in parsed_hits {
            let is_new = if let Some(existing) =
                store::get::<OfferHit>(&tx, "gmail-offer", &hit.message_id)?
            {
                hit.dismissed = existing.dismissed;
                hit.added_task_id = existing.added_task_id;
                false
            } else {
                new_offers = new_offers.saturating_add(1);
                true
            };

            if is_new
                && config.auto_add_todos
                && !hit.dismissed
                && hit.added_task_id.is_none()
                && hit.free_stake.is_some()
                && let Some(book_id) = hit.detected_book.clone()
                && books::active(&tx, &book_id).is_ok()
            {
                let spec = batch_from_hit(book_id, &hit);
                let ev = crate::ev::evaluate_batch(
                    &rates,
                    spec.qual_count,
                    spec.qual_stake,
                    spec.qual_format,
                    spec.free_count,
                    spec.free_stake,
                    spec.reward_format,
                    spec.free_stake_returned,
                );
                if rates.auto_prune && ev.evaluable && !ev.profitable {
                    skipped_negative_ev += 1;
                } else if let Ok((first_id, created)) = insert_offer_todos(&tx, &hit, &spec) {
                    hit.added_task_id = first_id;
                    auto_added_offers += 1;
                    auto_added_tasks += created;
                    if config.delete_after_add
                        && let Some(uid_key) = hit.email_uid.as_ref().or(Some(&hit.message_id))
                        && !to_delete_ids.iter().any(|existing| existing == uid_key)
                    {
                        to_delete_ids.push(uid_key.clone());
                    }
                }
            }
            store::put(&tx, "gmail-offer", &hit.message_id, &hit)?;
        }

        // Dismiss stale un-added offer rows from re-scanned emails that are no longer matched by current rules.
        let scanned_uid_nums: std::collections::HashSet<u64> = scanned_uids
            .iter()
            .filter_map(|u| parse_imap_uid(u).ok())
            .collect();
        let all_saved_before = store::list::<OfferHit>(&tx, "gmail-offer")?;
        for mut row in all_saved_before {
            if !row.value.dismissed
                && row.value.added_task_id.is_none()
                && !fresh_ids.contains(row.id.as_str())
                && let Ok(uid) = parse_imap_uid(row.value.email_uid.as_deref().unwrap_or(&row.id))
                && scanned_uid_nums.contains(&uid)
            {
                row.value.dismissed = true;
                store::put(&tx, "gmail-offer", &row.id, &row.value)?;
            }
        }

        // Only auto-delete an email from IMAP if NO sibling offers from that same email remain unhandled.
        let all_saved = store::list::<OfferHit>(&tx, "gmail-offer")?;
        to_delete_ids.retain(|uid_key| {
            let Ok(target_uid) = parse_imap_uid(uid_key) else {
                return false;
            };
            !all_saved.iter().any(|row| {
                !row.value.dismissed
                    && row.value.added_task_id.is_none()
                    && same_email_uid(&row.value, target_uid)
            })
        });

        let mut updated_config = read_config(&tx)?;
        updated_config.last_scan_at = Some(Utc::now());
        store::put(&tx, "settings", "gmail", &updated_config)?;
        tx.commit()?;
        (
            new_offers,
            auto_added_offers,
            auto_added_tasks,
            skipped_negative_ev,
            to_delete_ids,
        )
    };

    let mut deleted_emails = 0usize;
    for msg_id in to_delete_ids {
        if let Ok(uid) = parse_imap_uid(&msg_id)
            && imap::delete_message(&creds, uid).await.is_ok()
        {
            let mut db = app.store.open()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            dismiss_email_siblings(&tx, uid)?;
            tx.commit()?;
            deleted_emails += 1;
        }
    }

    let offers = {
        let db = app.store.open()?;
        list_active_offers(&db)?
    };
    let matched = offers.len();

    Ok(Json(ScanReport {
        scanned,
        matched,
        new_offers,
        auto_added_offers,
        auto_added_tasks,
        deleted_emails,
        skipped_bet_builder,
        skipped_non_sports,
        skipped_format,
        skipped_negative_ev,
        offers,
    }))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/add-todo`; converts a scanned offer into qualifying + reward To-dos atomically.
pub async fn add_todo(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<AddTodoInput>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    let (first_id, created, remaining_in_email) = {
        let mut db = app.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut hit: OfferHit = store::get(&tx, "gmail-offer", &id)?.ok_or(Error(
            StatusCode::NOT_FOUND,
            "That email offer was not found.",
        ))?;

        let default_spec = batch_from_hit(input.book.clone(), &hit);
        let spec = PlannedTodoBatch {
            book: input.book,
            qual_count: input.qualifying_count.unwrap_or(default_spec.qual_count),
            qual_stake: input.qualifying_stake.or(default_spec.qual_stake),
            qual_format: input.qualifying_format.unwrap_or(default_spec.qual_format),
            qual_acca: input.qualifying_acca.or(default_spec.qual_acca),
            qual_min_back: input.min_back.or(default_spec.qual_min_back),
            free_count: input.free_count.unwrap_or(default_spec.free_count),
            free_stake: input.free_stake.or(default_spec.free_stake),
            reward_format: input.reward_format.unwrap_or(default_spec.reward_format),
            reward_acca: input.reward_acca.or(default_spec.reward_acca),
            reward_min_back: input.reward_min_back.or(default_spec.reward_min_back),
            free_stake_returned: input
                .free_stake_returned
                .unwrap_or(default_spec.free_stake_returned),
        };
        let (first_id, created) = insert_offer_todos(&tx, &hit, &spec)?;
        hit.added_task_id = first_id.clone();
        store::put(&tx, "gmail-offer", &id, &hit)?;
        let remaining = count_remaining_siblings(&tx, &id)?;
        tx.commit()?;
        (first_id, created, remaining)
    };

    let mut email_deleted = false;
    let mut deleted_destination: Option<String> = None;
    let mut delete_error: Option<&'static str> = None;
    if input.delete_email && remaining_in_email == 0 {
        match delete_from_mailbox(&app, &id).await {
            Ok(destination) => {
                email_deleted = true;
                deleted_destination = destination;
                let mut db = app.store.open()?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if let Ok(uid) = parse_imap_uid(&id) {
                    dismiss_email_siblings(&tx, uid)?;
                } else if let Some(mut saved) = store::get::<OfferHit>(&tx, "gmail-offer", &id)? {
                    saved.dismissed = true;
                    store::put(&tx, "gmail-offer", &id, &saved)?;
                }
                tx.commit()?;
            }
            Err(err) => {
                delete_error = Some(err.1);
            }
        }
    }

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "added": created,
            "task_id": first_id,
            "email_deleted": email_deleted,
            "deleted_destination": deleted_destination,
            "delete_error": delete_error,
            "remaining_in_email": remaining_in_email,
        })),
    ))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/delete-email`; moves the email to Trash/Bin on IMAP and hides all offers from that email.
pub async fn delete_email(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>> {
    let uid = parse_imap_uid(&id)?;
    let destination = delete_from_mailbox(&app, &id).await?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    dismiss_email_siblings(&tx, uid)?;
    tx.commit()?;
    Ok(Json(serde_json::json!({
        "deleted": true,
        "destination": destination,
    })))
}

fn parse_imap_uid(message_id: &str) -> Result<u64> {
    let rest = message_id
        .strip_prefix("imap-")
        .ok_or_else(|| Error::bad("That email cannot be deleted over IMAP."))?;
    let uid_part = rest.split('-').next().unwrap_or(rest);
    uid_part
        .parse::<u64>()
        .map_err(|_| Error::bad("That email cannot be deleted over IMAP."))
}

fn same_email_uid(hit: &OfferHit, target_uid: u64) -> bool {
    let key = hit.email_uid.as_deref().unwrap_or(&hit.message_id);
    parse_imap_uid(key).is_ok_and(|uid| uid == target_uid)
}

fn count_remaining_siblings(tx: &Transaction<'_>, offer_id: &str) -> Result<usize> {
    let Ok(target_uid) = parse_imap_uid(offer_id) else {
        return Ok(0);
    };
    let rows = store::list::<OfferHit>(tx, "gmail-offer")?;
    Ok(rows
        .iter()
        .filter(|row| {
            row.id != offer_id
                && !row.value.dismissed
                && row.value.added_task_id.is_none()
                && same_email_uid(&row.value, target_uid)
        })
        .count())
}

fn dismiss_email_siblings(tx: &Transaction<'_>, target_uid: u64) -> Result<()> {
    let rows = store::list::<OfferHit>(tx, "gmail-offer")?;
    for mut row in rows {
        if !row.value.dismissed && same_email_uid(&row.value, target_uid) {
            row.value.dismissed = true;
            store::put(tx, "gmail-offer", &row.id, &row.value)?;
        }
    }
    Ok(())
}

async fn delete_from_mailbox(app: &Shared, message_id: &str) -> Result<Option<String>> {
    let uid = parse_imap_uid(message_id)?;
    let config = {
        let db = app.store.open()?;
        read_config(&db)?
    };
    let creds = read_imap_credentials(app, &config)?.ok_or_else(|| {
        Error::bad("Save your email address and IMAP App Password in Settings first.")
    })?;
    imap::delete_message(&creds, uid).await
}

/// HTTP handler for `POST /api/gmail/offers/{id}/dismiss`; hides an email offer hit permanently.
pub async fn dismiss(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(mut hit) = store::get::<OfferHit>(&tx, "gmail-offer", &id)? {
        hit.dismissed = true;
        store::put(&tx, "gmail-offer", &id, &hit)?;
    }
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in input.chars().enumerate() {
        if count >= max_chars {
            break;
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_gmail_app_password_and_validates_hostnames() {
        assert_eq!(
            normalise_app_password("imap.gmail.com", "abcd efgh ijkl mnop"),
            "abcdefghijklmnop"
        );
        assert_eq!(
            normalise_app_password("imap.fastmail.com", "my pass word"),
            "my pass word"
        );
        assert!(valid_hostname("imap.gmail.com"));
        assert!(valid_hostname("127.0.0.1"));
        assert!(!valid_hostname("imap.gmail.com\r\nLOGOUT"));
        assert_eq!(parse_imap_uid("imap-42").unwrap(), 42);
        assert_eq!(parse_imap_uid("imap-42-2").unwrap(), 42);
        assert!(parse_imap_uid("bad-id").is_err());
    }
}
