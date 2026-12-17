//! ============================================================================
//! Module:      crate::gmail
//! Purpose:     Google Sign-In (OAuth 2.0 PKCE) and Gmail reload-offer scanner.
//! Details:     Stores OAuth credentials and refresh tokens privately in
//!              `secrets.sqlite`, scans recent Gmail messages on demand for
//!              free-bet reload keywords, and converts matches into To-dos.
//! ============================================================================

mod client;
mod encoding;
pub mod parser;

pub(crate) use client::Endpoints;
#[cfg(test)]
pub use encoding::base64url_encode as test_base64url_encode;

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{DateTime, Utc};
use reqwest::Client;
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    StartupResult,
    books::{self, Book},
    calculator::Mode,
    gmail::{
        encoding::base64url_encode,
        parser::{analyse_email, extract_body_text, header_value},
    },
    server::{Error, Result, Shared},
    settings::valid_stake,
    store,
    tasks::{self, Filters, Format, Plan, Task},
};

/// Maximum concurrent pending Google OAuth sign-in flows kept in memory.
const MAX_PENDING_FLOWS: usize = 16;
/// Expiration lifetime for an in-flight OAuth `state` + PKCE verifier.
const PENDING_FLOW_TTL: Duration = Duration::from_secs(10 * 60);
/// Maximum number of custom offer keywords a user may configure.
const MAX_KEYWORDS: usize = 40;
/// Maximum byte length of a single keyword phrase.
const MAX_KEYWORD_BYTES: usize = 64;
/// Maximum Gmail messages fetched in a single scan.
const MAX_SCAN_MESSAGES: u16 = 100;
/// Maximum lookback days for a Gmail scan.
const MAX_LOOKBACK_DAYS: u16 = 90;

const SECRET_CLIENT_ID: &str = "gmail-client-id";
const SECRET_CLIENT_SECRET: &str = "gmail-client-secret";
const SECRET_REFRESH_TOKEN: &str = "gmail-refresh-token";
const SECRET_ACCESS_TOKEN: &str = "gmail-access-token";
const SECRET_ACCESS_EXPIRY: &str = "gmail-access-expiry";
const SECRET_ACCOUNT_EMAIL: &str = "gmail-account-email";

struct PendingFlow {
    verifier: String,
    redirect_uri: String,
    expires_at: Instant,
}

pub struct Gmail {
    http: Client,
    endpoints: Endpoints,
    pending: Mutex<HashMap<String, PendingFlow>>,
}

impl Gmail {
    /// Creates a `Gmail` runtime handle with default Google OAuth/Gmail endpoints.
    pub fn new() -> StartupResult<Self> {
        Ok(Self {
            http: client::build_http_client()?,
            endpoints: Endpoints::default(),
            pending: Mutex::default(),
        })
    }

    /// Creates a `Gmail` handle pointed at custom endpoints (unit/integration tests only).
    #[cfg(test)]
    pub fn with_endpoints(endpoints: Endpoints) -> StartupResult<Self> {
        Ok(Self {
            http: client::build_http_client()?,
            endpoints,
            pending: Mutex::default(),
        })
    }

    fn lock_pending(&self) -> MutexGuard<'_, HashMap<String, PendingFlow>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub keywords: Vec<String>,
    pub lookback_days: u16,
    pub max_messages: u16,
    pub last_scan_at: Option<DateTime<Utc>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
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
        "freebet",
        "reload",
        "bet & get",
        "bet and get",
        "money back",
        "risk free",
        "bonus bet",
        "bet club",
        "price boost",
        "odds boost",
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
    pub oauth_configured: bool,
    pub client_id_hint: Option<String>,
    pub has_client_secret: bool,
    pub connected: bool,
    pub email: Option<String>,
    pub config: Config,
    pub offers: Vec<OfferHit>,
}

#[derive(Debug, Deserialize)]
pub struct CredentialsInput {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
}

#[derive(Debug, Deserialize)]
pub struct ConfigInput {
    pub keywords: Vec<String>,
    pub lookback_days: u16,
    pub max_messages: u16,
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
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
}

fn read_oauth_credentials(app: &Shared) -> Result<(Option<String>, Option<String>)> {
    let client_id = app
        .secrets
        .get(SECRET_CLIENT_ID)?
        .or_else(|| std::env::var("GOOGLE_OAUTH_CLIENT_ID").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let client_secret = app
        .secrets
        .get(SECRET_CLIENT_SECRET)?
        .or_else(|| std::env::var("GOOGLE_OAUTH_CLIENT_SECRET").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok((client_id, client_secret))
}

fn mask_client_id(id: &str) -> String {
    if id.len() <= 14 {
        return id.to_owned();
    }
    let start = &id[..8];
    let end = &id[id.len() - 6..];
    format!("{start}…{end}")
}

fn read_config(db: &rusqlite::Connection) -> Result<Config> {
    Ok(store::get::<Config>(db, "settings", "gmail")?.unwrap_or_default())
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

/// HTTP handler for `GET /api/gmail`; returns Google connection state, keywords, and detected offers.
pub async fn status(State(app): State<Shared>) -> Result<Json<StatusReport>> {
    let (client_id, client_secret) = read_oauth_credentials(&app)?;
    let refresh_token = app.secrets.get(SECRET_REFRESH_TOKEN)?;
    let email = app.secrets.get(SECRET_ACCOUNT_EMAIL)?;
    let db = app.store.open()?;
    let config = read_config(&db)?;
    let offers = list_active_offers(&db)?;
    Ok(Json(StatusReport {
        oauth_configured: client_id.is_some(),
        client_id_hint: client_id.as_deref().map(mask_client_id),
        has_client_secret: client_secret.is_some(),
        connected: refresh_token.is_some(),
        email,
        config,
        offers,
    }))
}

/// HTTP handler for `PUT /api/gmail/credentials`; saves Google OAuth Client ID and optional Secret privately.
pub async fn save_credentials(
    State(app): State<Shared>,
    Json(input): Json<CredentialsInput>,
) -> Result<StatusCode> {
    let client_id = input.client_id.trim();
    let client_secret = input.client_secret.trim();
    if client_id.is_empty()
        || client_id.len() > 256
        || !client_id.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::bad(
            "Enter a valid Google OAuth Client ID without spaces.",
        ));
    }
    if client_secret.len() > 256 || !client_secret.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::bad(
            "Enter a valid Google OAuth Client Secret without spaces.",
        ));
    }
    app.secrets.save(SECRET_CLIENT_ID, Some(client_id))?;
    if !client_secret.is_empty() {
        app.secrets.save(SECRET_CLIENT_SECRET, Some(client_secret))?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `PUT /api/gmail/config`; validates and saves offer keywords and scan bounds.
pub async fn save_config(
    State(app): State<Shared>,
    Json(input): Json<ConfigInput>,
) -> Result<StatusCode> {
    if !(1..=MAX_LOOKBACK_DAYS).contains(&input.lookback_days) {
        return Err(Error::bad(
            "Choose a lookback window between 1 and 90 days.",
        ));
    }
    if !(5..=MAX_SCAN_MESSAGES).contains(&input.max_messages) {
        return Err(Error::bad(
            "Choose between 5 and 100 emails per scan.",
        ));
    }
    let mut cleaned = Vec::new();
    for raw in input.keywords {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > MAX_KEYWORD_BYTES || trimmed.chars().any(char::is_control) {
            return Err(Error::bad(
                "Keep each keyword phrase within 64 printable characters.",
            ));
        }
        if !cleaned
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            cleaned.push(trimmed.to_owned());
        }
        if cleaned.len() > MAX_KEYWORDS {
            return Err(Error::bad("Configure at most 40 keywords."));
        }
    }
    if cleaned.is_empty() {
        return Err(Error::bad("Add at least one offer keyword to scan for."));
    }
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing = read_config(&tx)?;
    let next = Config {
        keywords: cleaned,
        lookback_days: input.lookback_days,
        max_messages: input.max_messages,
        last_scan_at: existing.last_scan_at,
    };
    store::put(&tx, "settings", "gmail", &next)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn infer_redirect_uri(headers: &HeaderMap) -> Result<String> {
    if let Ok(explicit) = std::env::var("GOOGLE_OAUTH_REDIRECT_URI")
        && !explicit.trim().is_empty()
    {
        return Ok(explicit.trim().to_owned());
    }
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::bad("Could not determine the app host for Google Sign-In."))?;
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').next().unwrap_or("").trim())
        .filter(|value| matches!(*value, "http" | "https"))
        .unwrap_or_else(|| {
            if host.starts_with("localhost") || host.starts_with("127.0.0.1") {
                "http"
            } else {
                "https"
            }
        });
    Ok(format!("{proto}://{host}/api/gmail/callback"))
}

/// HTTP handler for `POST /api/gmail/auth/start`; mints a PKCE state and returns the Google Sign-In URL.
pub async fn start_auth(
    State(app): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>> {
    let (client_id, _) = read_oauth_credentials(&app)?;
    let client_id = client_id.ok_or_else(|| {
        Error::bad("Save your Google OAuth Client ID first before signing in with Google.")
    })?;
    let redirect_uri = infer_redirect_uri(&headers)?;

    let state = format!(
        "{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let verifier_bytes: [u8; 32] = rand::random();
    let verifier = base64url_encode(&verifier_bytes);
    let challenge = base64url_encode(&Sha256::digest(verifier.as_bytes()));

    let mut pending = app.gmail.lock_pending();
    let now = Instant::now();
    pending.retain(|_, flow| flow.expires_at > now);
    if pending.len() >= MAX_PENDING_FLOWS {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many Google sign-in attempts in progress. Wait a moment and try again.",
        ));
    }
    pending.insert(
        state.clone(),
        PendingFlow {
            verifier,
            redirect_uri: redirect_uri.clone(),
            expires_at: now + PENDING_FLOW_TTL,
        },
    );
    drop(pending);

    let url = client::authorization_url(
        &app.gmail.endpoints,
        &client_id,
        &redirect_uri,
        &state,
        &challenge,
    );
    Ok(Json(serde_json::json!({ "url": url, "redirect_uri": redirect_uri })))
}

/// Public OAuth callback handler for `GET /api/gmail/callback`; authenticated via single-use 256-bit `state`.
pub async fn callback(
    State(app): State<Shared>,
    Query(query): Query<CallbackQuery>,
) -> Response {
    if query.error.is_some() {
        return Redirect::to("/#gmail?status=cancelled").into_response();
    }
    let (Some(state), Some(code)) = (query.state.as_deref(), query.code.as_deref()) else {
        return Redirect::to("/#gmail?status=error").into_response();
    };
    let flow = {
        let mut pending = app.gmail.lock_pending();
        let now = Instant::now();
        pending.retain(|_, item| item.expires_at > now);
        pending.remove(state)
    };
    let Some(flow) = flow else {
        return Redirect::to("/#gmail?status=expired").into_response();
    };

    let Ok((Some(client_id), client_secret)) = read_oauth_credentials(&app) else {
        return Redirect::to("/#gmail?status=error").into_response();
    };
    let Ok(tokens) = client::exchange_code(
        &app.gmail.http,
        &app.gmail.endpoints,
        &client_id,
        client_secret.as_deref(),
        &flow.redirect_uri,
        code,
        &flow.verifier,
    )
    .await
    else {
        return Redirect::to("/#gmail?status=exchange_failed").into_response();
    };

    let Ok(profile) =
        client::fetch_profile(&app.gmail.http, &app.gmail.endpoints, &tokens.access_token).await
    else {
        return Redirect::to("/#gmail?status=profile_failed").into_response();
    };

    let expiry = Utc::now() + chrono::Duration::seconds(tokens.expires_in.saturating_sub(60).max(0));
    let save_result = (|| -> rusqlite::Result<()> {
        app.secrets
            .save(SECRET_ACCESS_TOKEN, Some(&tokens.access_token))?;
        app.secrets
            .save(SECRET_ACCESS_EXPIRY, Some(&expiry.to_rfc3339()))?;
        if let Some(refresh) = tokens.refresh_token.as_deref() {
            app.secrets.save(SECRET_REFRESH_TOKEN, Some(refresh))?;
        }
        app.secrets
            .save(SECRET_ACCOUNT_EMAIL, Some(&profile.email_address))?;
        Ok(())
    })();
    if save_result.is_err() {
        return Redirect::to("/#gmail?status=storage_error").into_response();
    }
    Redirect::to("/#gmail?status=connected").into_response()
}

/// HTTP handler for `POST /api/gmail/disconnect`; revokes and deletes stored Google tokens.
pub async fn disconnect(State(app): State<Shared>) -> Result<StatusCode> {
    let token = app
        .secrets
        .get(SECRET_REFRESH_TOKEN)?
        .or(app.secrets.get(SECRET_ACCESS_TOKEN)?);
    if let Some(token) = token {
        client::revoke_token(&app.gmail.http, &app.gmail.endpoints, &token).await;
    }
    app.secrets.save(SECRET_REFRESH_TOKEN, None)?;
    app.secrets.save(SECRET_ACCESS_TOKEN, None)?;
    app.secrets.save(SECRET_ACCESS_EXPIRY, None)?;
    app.secrets.save(SECRET_ACCOUNT_EMAIL, None)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn valid_access_token(app: &Shared) -> Result<String> {
    let cached_token = app.secrets.get(SECRET_ACCESS_TOKEN)?;
    let cached_expiry = app.secrets.get(SECRET_ACCESS_EXPIRY)?;
    if let (Some(token), Some(expiry_raw)) = (cached_token, cached_expiry)
        && let Ok(expiry) = DateTime::parse_from_rfc3339(&expiry_raw)
        && expiry.with_timezone(&Utc) > Utc::now()
    {
        return Ok(token);
    }
    let (Some(client_id), client_secret) = read_oauth_credentials(app)? else {
        return Err(Error::bad("Configure your Google OAuth Client ID first."));
    };
    let refresh_token = app
        .secrets
        .get(SECRET_REFRESH_TOKEN)?
        .ok_or_else(|| Error::bad("Sign in with Google first before scanning Gmail."))?;
    let refreshed = client::refresh_access_token(
        &app.gmail.http,
        &app.gmail.endpoints,
        &client_id,
        client_secret.as_deref(),
        &refresh_token,
    )
    .await?;
    let expiry =
        Utc::now() + chrono::Duration::seconds(refreshed.expires_in.saturating_sub(60).max(0));
    app.secrets
        .save(SECRET_ACCESS_TOKEN, Some(&refreshed.access_token))?;
    app.secrets
        .save(SECRET_ACCESS_EXPIRY, Some(&expiry.to_rfc3339()))?;
    Ok(refreshed.access_token)
}

fn build_gmail_query(config: &Config) -> String {
    let mut terms = Vec::new();
    for kw in config.keywords.iter().take(15) {
        let clean = kw.replace('"', "").trim().to_owned();
        if !clean.is_empty() {
            terms.push(format!("\"{clean}\""));
        }
    }
    if terms.is_empty() {
        format!("newer_than:{}d", config.lookback_days)
    } else {
        format!(
            "newer_than:{}d ({})",
            config.lookback_days,
            terms.join(" OR ")
        )
    }
}

/// HTTP handler for `POST /api/gmail/scan`; explicitly scans recent Gmail messages for reload offers.
pub async fn scan(State(app): State<Shared>) -> Result<Json<ScanReport>> {
    let access_token = valid_access_token(&app).await?;
    let (config, books) = {
        let db = app.store.open()?;
        (read_config(&db)?, store::list::<Book>(&db, "book")?)
    };
    let query = build_gmail_query(&config);
    let refs = client::list_messages(
        &app.gmail.http,
        &app.gmail.endpoints,
        &access_token,
        &query,
        config.max_messages,
    )
    .await?;

    let mut parsed_hits = Vec::new();
    for item in &refs {
        let Ok(detail) =
            client::fetch_message(&app.gmail.http, &app.gmail.endpoints, &access_token, &item.id)
                .await
        else {
            continue;
        };
        let subject = header_value(&detail.payload, "Subject");
        let from = header_value(&detail.payload, "From");
        let body = extract_body_text(&detail.payload);
        let Some(parsed) = analyse_email(from, subject, &body, &config.keywords, &books) else {
            continue;
        };
        let received_at = detail
            .internal_date
            .as_deref()
            .and_then(|ms| ms.parse::<i64>().ok())
            .and_then(DateTime::from_timestamp_millis)
            .unwrap_or_else(Utc::now);
        parsed_hits.push(OfferHit {
            message_id: detail.id,
            subject: truncate_chars(if subject.is_empty() { "(No subject)" } else { subject }, 200),
            from: truncate_chars(from, 160),
            received_at,
            snippet: truncate_chars(&detail.snippet, 240),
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
        scanned: refs.len(),
        matched,
        new_offers,
        offers,
    }))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/add-todo`; converts a scanned Gmail offer into To-dos atomically.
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

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut hit: OfferHit = store::get(&tx, "gmail-offer", &id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "That Gmail offer was not found.",
    ))?;
    books::active(&tx, &input.book)?;

    let mut plan = Plan {
        filters: Filters {
            min_back: input.min_back.filter(|v| (1.01..=10_000.0).contains(v)),
            ..Filters::default()
        },
        ..Plan::default()
    };
    let note = format!("From Gmail ({}): {}", hit.from, hit.snippet);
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

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "added": created, "task_id": first_id })),
    ))
}

/// HTTP handler for `POST /api/gmail/offers/{id}/dismiss`; hides a Gmail offer hit permanently.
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
    fn builds_bounded_gmail_search_query_and_masks_client_id() {
        let cfg = Config {
            keywords: vec!["free bet".into(), "reload \"promo\"".into()],
            lookback_days: 14,
            max_messages: 25,
            last_scan_at: None,
        };
        let query = build_gmail_query(&cfg);
        assert_eq!(query, "newer_than:14d (\"free bet\" OR \"reload promo\")");
        assert_eq!(mask_client_id("1234567890-abcdef.apps.googleusercontent.com"), "12345678…nt.com");
    }
}
