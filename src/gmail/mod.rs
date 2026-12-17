//! ============================================================================
//! Module:      crate::gmail
//! Purpose:     Read-only IMAP email scanner for bookmaker reload offers.
//! Details:     Stores IMAP email and App Password privately in `secrets.sqlite`,
//!              scans recent mailbox messages on explicit user action over TLS
//!              using read-only `EXAMINE` + `BODY.PEEK`, persists matching offer
//!              hits, and converts selected hits directly into To-dos.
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
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};

use crate::{
    books::{self, Book},
    calculator::Mode,
    gmail::{
        imap::Credentials,
        parser::analyse_email,
    },
    server::{Error, Result, Shared},
    settings::valid_stake,
    store,
    tasks::{self, Filters, Format, Plan, Task},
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
    pub host: String,
    pub port: u16,
    pub mailbox: String,
    pub keywords: Vec<String>,
    pub lookback_days: u16,
    pub max_messages: u16,
    pub last_scan_at: Option<DateTime<Utc>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: DEFAULT_IMAP_HOST.into(),
            port: DEFAULT_IMAP_PORT,
            mailbox: DEFAULT_MAILBOX.into(),
            keywords: default_keywords(),
            lookback_days: 7,
            max_messages: 50,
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
        "money back",
        "risk free",
        "bonus bet",
        "price boost",
        "refund as a free bet",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OfferHit {
    pub message_id: String,
    pub subject: String,
    pub from: String,
    pub received_at: DateTime<Utc>,
    pub snippet: String,
    pub matched_keywords: Vec<String>,
    pub detected_book: Option<String>,
    pub detected_book_name: Option<String>,
    pub qualifying_stake: Option<f64>,
    pub free_stake: Option<f64>,
    pub min_odds: Option<f64>,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub added_task_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StatusReport {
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
}

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub scanned: usize,
    pub matched: usize,
    pub new_offers: usize,
    pub offers: Vec<OfferHit>,
}

#[derive(Debug, Deserialize)]
pub struct AddTodoInput {
    pub book: String,
    #[serde(default)]
    pub qualifying_count: Option<u8>,
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub free_count: Option<u8>,
    pub free_stake: Option<f64>,
    pub min_back: Option<f64>,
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

fn list_active_offers(db: &rusqlite::Connection) -> Result<Vec<OfferHit>> {
    let mut offers: Vec<OfferHit> = store::list::<OfferHit>(db, "gmail-offer")?
        .into_iter()
        .map(|row| row.value)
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

/// HTTP handler for `GET /api/gmail`; returns IMAP configuration status, keywords, and detected offers.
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
    let offers = list_active_offers(&db)?;
    Ok(Json(StatusReport {
        configured: email.is_some() && has_password,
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
        || email.bytes().any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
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
        return Err(Error::bad("Enter a valid IMAP server hostname (e.g. imap.gmail.com)."));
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
    app.secrets.save(SECRET_IMAP_EMAIL, None)?;
    app.secrets.save(SECRET_IMAP_PASSWORD, None)?;
    for legacy in LEGACY_OAUTH_SECRETS {
        let _ = app.secrets.save(legacy, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `POST /api/gmail/test`; verifies IMAP TLS login and read-only mailbox access.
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

/// HTTP handler for `PUT /api/gmail/config`; updates keyword list and scan lookback/message bounds.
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
        if !cleaned.iter().any(|existing: &String| existing.eq_ignore_ascii_case(kw)) {
            cleaned.push(kw.to_owned());
        }
        if cleaned.len() >= MAX_KEYWORDS {
            break;
        }
    }
    if cleaned.is_empty() {
        return Err(Error::bad("Add at least one reload offer keyword to scan for."));
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut current = read_config(&tx)?;
    current.keywords = cleaned;
    current.lookback_days = input.lookback_days;
    current.max_messages = input.max_messages;
    store::put(&tx, "settings", "gmail", &current)?;
    tx.commit()?;
    Ok(Json(current))
}

/// HTTP handler for `POST /api/gmail/scan`; explicitly scans recent IMAP emails in read-only mode.
pub async fn scan(State(app): State<Shared>) -> Result<Json<ScanReport>> {
    let (config, books) = {
        let db = app.store.open()?;
        (read_config(&db)?, store::list::<Book>(&db, "book")?)
    };
    let creds = read_imap_credentials(&app, &config)?.ok_or_else(|| {
        Error::bad("Save your email address and IMAP App Password in Settings first.")
    })?;

    let fetched = imap::fetch_recent(&creds, config.lookback_days, config.max_messages).await?;
    let scanned = fetched.len();

    let mut parsed_hits = Vec::new();
    for msg in fetched {
        let Some(parsed) = analyse_email(&msg.from, &msg.subject, &msg.body, &config.keywords, &books) else {
            continue;
        };
        let subject = if msg.subject.is_empty() {
            "(No subject)"
        } else {
            &msg.subject
        };
        parsed_hits.push(OfferHit {
            message_id: msg.uid,
            subject: truncate_chars(subject, 200),
            from: truncate_chars(&msg.from, 160),
            received_at: msg.received_at,
            snippet: truncate_chars(&msg.snippet, 240),
            matched_keywords: parsed.matched_keywords,
            detected_book: parsed.detected_book,
            detected_book_name: parsed.detected_book_name,
            qualifying_stake: parsed.qualifying_stake,
            free_stake: parsed.free_stake,
            min_odds: parsed.min_odds,
            dismissed: false,
            added_task_id: None,
        });
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut new_offers = 0usize;
    for mut hit in parsed_hits {
        if let Some(existing) = store::get::<OfferHit>(&tx, "gmail-offer", &hit.message_id)? {
            hit.dismissed = existing.dismissed;
            hit.added_task_id = existing.added_task_id;
        } else {
            new_offers = new_offers.saturating_add(1);
        }
        store::put(&tx, "gmail-offer", &hit.message_id, &hit)?;
    }
    let mut updated_config = read_config(&tx)?;
    updated_config.last_scan_at = Some(Utc::now());
    store::put(&tx, "settings", "gmail", &updated_config)?;
    let offers = list_active_offers(&tx)?;
    tx.commit()?;

    let matched = offers.len();
    Ok(Json(ScanReport {
        scanned,
        matched,
        new_offers,
        offers,
    }))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/add-todo`; converts a scanned offer into To-dos atomically.
pub async fn add_todo(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<AddTodoInput>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    let qual_count = input.qualifying_count.unwrap_or(1);
    let free_count = input.free_count.unwrap_or(1);
    let total = u16::from(qual_count) + u16::from(free_count);
    if total == 0 || total > 10 {
        return Err(Error::bad("Choose between 1 and 10 bets to add."));
    }
    if qual_count > 0 && input.qualifying_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive qualifying stake up to £10,000."));
    }
    if free_count > 0 && input.free_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive free bet stake up to £10,000."));
    }

    let (first_id, created) = {
        let mut db = app.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut hit: OfferHit = store::get(&tx, "gmail-offer", &id)?.ok_or(Error(
            StatusCode::NOT_FOUND,
            "That email offer was not found.",
        ))?;
        books::active(&tx, &input.book)?;

        let mut plan = Plan {
            filters: Filters {
                min_back: input.min_back.filter(|v| (1.01..=10_000.0).contains(v)),
                ..Filters::default()
            },
            ..Plan::default()
        };
        let note = format!("From Email ({}): {}", hit.from, hit.snippet);
        let note = truncate_chars(&note, 3_500);
        let mut first_id = None;
        let mut created = 0usize;

        for i in 1..=qual_count {
            plan.free_stake_returned = false;
            let task = Task {
                book: input.book.clone(),
                title: tasks::batch_title(&hit.subject, Mode::Qualifying, i, qual_count, total),
                mode: Mode::Qualifying,
                stake: input.qualifying_stake,
                format: Format::Single,
                acca: None,
                mixed_formats: false,
                note: note.clone(),
                plan: plan.clone(),
                club_id: None,
            };
            let task_id = store::id();
            store::put(&tx, "task", &task_id, &task)?;
            if first_id.is_none() {
                first_id = Some(task_id);
            }
            created += 1;
        }
        for i in 1..=free_count {
            let task = Task {
                book: input.book.clone(),
                title: tasks::batch_title(&hit.subject, Mode::Freebet, i, free_count, total),
                mode: Mode::Freebet,
                stake: input.free_stake,
                format: Format::Single,
                acca: None,
                mixed_formats: false,
                note: note.clone(),
                plan: plan.clone(),
                club_id: None,
            };
            let task_id = store::id();
            store::put(&tx, "task", &task_id, &task)?;
            if first_id.is_none() {
                first_id = Some(task_id);
            }
            created += 1;
        }
        hit.added_task_id = first_id.clone();
        store::put(&tx, "gmail-offer", &id, &hit)?;
        tx.commit()?;
        (first_id, created)
    };

    let mut email_deleted = false;
    let mut deleted_destination: Option<String> = None;
    let mut delete_error: Option<&'static str> = None;
    if input.delete_email {
        match delete_from_mailbox(&app, &id).await {
            Ok(destination) => {
                email_deleted = true;
                deleted_destination = destination;
                let mut db = app.store.open()?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if let Some(mut saved) = store::get::<OfferHit>(&tx, "gmail-offer", &id)? {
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
        })),
    ))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/delete-email`; moves the email to Trash/Bin on IMAP and hides the hit.
pub async fn delete_email(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>> {
    let destination = delete_from_mailbox(&app, &id).await?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(mut hit) = store::get::<OfferHit>(&tx, "gmail-offer", &id)? {
        hit.dismissed = true;
        store::put(&tx, "gmail-offer", &id, &hit)?;
    }
    tx.commit()?;
    Ok(Json(serde_json::json!({
        "deleted": true,
        "destination": destination,
    })))
}

fn parse_imap_uid(message_id: &str) -> Result<u64> {
    message_id
        .strip_prefix("imap-")
        .and_then(|digits| digits.parse::<u64>().ok())
        .ok_or_else(|| Error::bad("That email cannot be deleted over IMAP."))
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
    }
}
