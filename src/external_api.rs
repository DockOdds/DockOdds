//! ============================================================================
//! Module:      crate::external_api
//! Purpose:     Optional Bearer-authenticated REST API for external free-bet submission.
//! Details:     Disabled by default in Settings (`external_api_enabled = false`).
//!              Stores only a SHA-256 hash of the generated bearer token inside
//!              the private secrets vault, verifies tokens in constant time with
//!              failed-attempt rate limiting, supports idempotent retries, and
//!              exposes `/api/v1/free-bets` and `/api/v1/bookmakers`.
//! ============================================================================

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    books::{self, BalanceInput, Book, Category, CredentialsInput},
    calculator::{Mode, Prices},
    ledger,
    server::{App, Error, Result, Shared},
    settings::{self, Exchange, valid_stake},
    store,
    tasks::{self, AccaRules, Details, Filters, Format, Plan, Task},
};

/// Secret vault key storing the lowercase 64-hex SHA-256 hash of the bearer token.
const TOKEN_HASH_SECRET: &str = "external-api-token-hash";
/// Human-identifiable prefix for generated external API bearer tokens.
const TOKEN_PREFIX: &str = "dockodds_fb_";
/// SQLite collection storing idempotency receipts for external free-bet submissions.
const IDEMPOTENCY_KIND: &str = "external_freebet_req";
/// Maximum number of free bets accepted in a single REST API submission.
const MAX_BATCH_COUNT: u8 = 20;
/// Maximum byte length permitted for an idempotency key.
const MAX_IDEMPOTENCY_BYTES: usize = 128;
/// Maximum failed bearer-auth attempts allowed per rolling 60-second window.
const MAX_FAILED_AUTH_ATTEMPTS: usize = 12;

/// Runtime rate-limiter state for failed external API authentication attempts.
#[derive(Default)]
pub struct ExternalApi {
    failed_attempts: Mutex<VecDeque<Instant>>,
}

impl ExternalApi {
    /// Acquires the failed-attempts deque mutex, recovering cleanly if poisoned.
    fn lock_attempts(&self) -> MutexGuard<'_, VecDeque<Instant>> {
        self.failed_attempts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns `true` when recent failed attempts have reached the rolling rate limit.
    fn is_rate_limited(&self) -> bool {
        let mut attempts = self.lock_attempts();
        attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
        attempts.len() >= MAX_FAILED_AUTH_ATTEMPTS
    }

    /// Records a failed bearer-token authentication attempt.
    fn record_failure(&self) {
        let mut attempts = self.lock_attempts();
        attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
        attempts.push_back(Instant::now());
    }
}

/// Checks whether an external API bearer token hash is currently stored in `secrets`.
pub fn has_token(app: &App) -> Result<bool> {
    Ok(app.secrets.get(TOKEN_HASH_SECRET)?.is_some())
}

/// Decodes a 64-character hexadecimal SHA-256 digest into a fixed 32-byte array.
fn decode_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.trim().as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    for (idx, chunk) in pairs.iter().enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Some(out)
}

/// Converts one ASCII hex digit byte into its numeric nibble value (`0..=15`).
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Formats a 32-byte digest as a 64-character lowercase hexadecimal string.
fn encode_sha256_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len().saturating_mul(2));
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Extracts the bearer token from `Authorization: Bearer <token>`.
fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return None;
    }
    Some(trimmed)
}

/// Builds a `401 Unauthorized` response carrying `WWW-Authenticate: Bearer`.
fn unauthorized(message: &'static str) -> Response {
    let mut response = Error(StatusCode::UNAUTHORIZED, message).into_response();
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"DockOdds\""),
    );
    response
}

/// Middleware protecting `/api/v1/*` with the Settings enable toggle and constant-time Bearer auth.
pub async fn require_bearer(State(app): State<Shared>, request: Request, next: Next) -> Response {
    let enabled = match app
        .store
        .open()
        .map_err(Error::from)
        .and_then(|db| settings::read(&db))
    {
        Ok(cfg) => cfg.external_api_enabled,
        Err(error) => return error.into_response(),
    };
    if !enabled {
        return Error(
            StatusCode::FORBIDDEN,
            "External free-bet REST API is disabled in Settings.",
        )
        .into_response();
    }

    let stored_hash = match app.secrets.get(TOKEN_HASH_SECRET) {
        Ok(Some(raw)) => match decode_sha256_hex(&raw) {
            Some(bytes) => bytes,
            None => {
                return Error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Regenerate the External API token in Settings.",
                )
                .into_response();
            }
        },
        Ok(None) => {
            return Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Generate an External API token in Settings before calling this endpoint.",
            )
            .into_response();
        }
        Err(_) => {
            return Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not verify the External API token.",
            )
            .into_response();
        }
    };

    if app.external_api.is_rate_limited() {
        return Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many invalid API token attempts. Wait a minute and try again.",
        )
        .into_response();
    }

    let Some(presented) = extract_bearer(request.headers()) else {
        app.external_api.record_failure();
        return unauthorized("Include an Authorization: Bearer <token> header.");
    };

    let candidate = Sha256::digest(presented.as_bytes());
    if !bool::from(candidate[..].ct_eq(&stored_hash)) {
        app.external_api.record_failure();
        return unauthorized("Invalid External API bearer token.");
    }

    next.run(request).await
}

/// Payload for `PUT /api/settings/external-api`.
#[derive(Deserialize)]
pub struct ToggleInput {
    enabled: bool,
    #[serde(default)]
    allow_credentials: Option<bool>,
}

/// HTTP handler for `PUT /api/settings/external-api`; enables or disables the external REST API and credential scope.
pub async fn set_enabled(
    State(app): State<Shared>,
    Json(input): Json<ToggleInput>,
) -> Result<Json<Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut current = settings::read(&tx)?;
    current.external_api_enabled = input.enabled;
    if let Some(allow_creds) = input.allow_credentials {
        current.external_api_allow_credentials = allow_creds;
    }
    store::put(&tx, "settings", "default", &current)?;
    tx.commit()?;
    Ok(Json(json!({
        "enabled": current.external_api_enabled,
        "allow_credentials": current.external_api_allow_credentials,
        "token_configured": has_token(&app)?,
    })))
}

/// HTTP handler for `POST /api/settings/external-api/token`; generates and stores a new hashed token.
pub async fn generate_token(State(app): State<Shared>) -> Result<(StatusCode, Json<Value>)> {
    let raw = format!(
        "{TOKEN_PREFIX}{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let digest = Sha256::digest(raw.as_bytes());
    let hex_hash = encode_sha256_hex(&digest);
    app.secrets.save(TOKEN_HASH_SECRET, Some(&hex_hash))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "token": raw,
            "token_configured": true,
        })),
    ))
}

/// HTTP handler for `DELETE /api/settings/external-api/token`; revokes the active external API token.
pub async fn revoke_token(State(app): State<Shared>) -> Result<StatusCode> {
    app.secrets.save(TOKEN_HASH_SECRET, None)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Default batch count (`1`) when omitted in `POST /api/v1/free-bets`.
fn default_count() -> u8 {
    1
}

/// Input payload for `POST /api/v1/free-bets`.
#[derive(Deserialize)]
pub struct SubmitFreeBetInput {
    book: String,
    stake: f64,
    #[serde(default = "default_count")]
    count: u8,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    stake_returned: bool,
    #[serde(default)]
    due: Option<NaiveDate>,
    #[serde(default)]
    league: Option<String>,
    #[serde(default)]
    min_odds: Option<f64>,
    #[serde(default)]
    max_odds: Option<f64>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    offer_label: Option<String>,
}

/// Serialised free-bet record returned by `/api/v1/free-bets`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FreeBetRecord {
    pub id: String,
    pub book: String,
    pub book_name: String,
    pub title: String,
    pub stake: Option<f64>,
    pub stake_returned: bool,
    pub due: Option<NaiveDate>,
    pub league: Option<String>,
    pub min_odds: Option<f64>,
    pub max_odds: Option<f64>,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acca: Option<tasks::AccaRules>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_label: Option<String>,
}

/// Response body returned by `POST /api/v1/free-bets`.
#[derive(Serialize)]
pub struct SubmitFreeBetResponse {
    pub duplicate: bool,
    pub count: usize,
    pub free_bets: Vec<FreeBetRecord>,
}

/// Stored idempotency receipt preventing duplicate external free-bet submissions on retry.
#[derive(Deserialize, Serialize)]
struct IdempotencyReceipt {
    free_bets: Vec<FreeBetRecord>,
}

/// Normalises a bookmaker identifier or display name for case- and punctuation-insensitive lookup.
fn normalise_book_token(raw: &str) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// Resolves a bookmaker by ID or display name and validates that it is not gubbed/blocked.
fn resolve_active_book(db: &Connection, query: &str) -> Result<(String, Book)> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 120 {
        return Err(Error::bad("Provide a valid bookmaker ID or name in 'book'."));
    }
    if store::get::<Book>(db, "book", trimmed)?.is_some() {
        let active = books::active(db, trimmed)?;
        return Ok((trimmed.to_owned(), active));
    }

    let wanted_lower = trimmed.to_ascii_lowercase();
    let wanted_norm = normalise_book_token(trimmed);
    let all = store::list::<Book>(db, "book")?;
    let matched_id = all
        .iter()
        .find(|row| {
            row.id.eq_ignore_ascii_case(&wanted_lower)
                || row.value.name.eq_ignore_ascii_case(&wanted_lower)
        })
        .or_else(|| {
            if wanted_norm.is_empty() {
                None
            } else {
                all.iter().find(|row| {
                    normalise_book_token(&row.id) == wanted_norm
                        || normalise_book_token(&row.value.name) == wanted_norm
                })
            }
        })
        .map(|row| row.id.clone())
        .ok_or(Error(
            StatusCode::NOT_FOUND,
            "Bookmaker not found. Call GET /api/v1/bookmakers to list valid bookmaker IDs.",
        ))?;

    let active = books::active(db, &matched_id)?;
    Ok((matched_id, active))
}

/// Validates and extracts an optional idempotency key from the JSON payload or `Idempotency-Key` header.
fn resolve_idempotency_key<'a>(
    headers: &'a HeaderMap,
    body_key: Option<&'a str>,
) -> Result<Option<String>> {
    let header_key = match headers.get("idempotency-key") {
        Some(value) => Some(
            value
                .to_str()
                .map_err(|_| Error::bad("Idempotency-Key header must be valid ASCII text."))?,
        ),
        None => None,
    };
    let raw = body_key.or(header_key).map(str::trim).filter(|s| !s.is_empty());
    let Some(key) = raw else {
        return Ok(None);
    };
    if key.len() > MAX_IDEMPOTENCY_BYTES || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Error::bad(
            "Idempotency key must be 1–128 printable ASCII characters without spaces.",
        ));
    }
    Ok(Some(key.to_owned()))
}

/// Formats a GBP stake cleanly for default free-bet titles (`£10` vs `£12.50`).
fn format_stake_label(stake: f64) -> String {
    if (stake - stake.round()).abs() < 1e-6 {
        format!("£{:.0}", stake.round())
    } else {
        format!("£{stake:.2}")
    }
}

/// Converts a stored `Task` and resolved bookmaker name into a public REST API `FreeBetRecord`.
fn to_record(id: String, book_name: String, task: &Task) -> FreeBetRecord {
    FreeBetRecord {
        id,
        book: task.book.clone(),
        book_name,
        title: task.title.clone(),
        stake: task.stake,
        stake_returned: task.plan.free_stake_returned,
        due: task.plan.due,
        league: task.plan.league.clone(),
        min_odds: task.plan.filters.min_back,
        max_odds: task.plan.filters.max_back,
        note: task.note.clone(),
        acca: task.acca,
        offer_group: task.offer_group.clone(),
        offer_label: task.offer_label.clone(),
    }
}

/// HTTP handler for `POST /api/v1/free-bets`; creates 1–20 pending free-bet to-dos atomically.
pub async fn submit_free_bets(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<SubmitFreeBetInput>,
) -> Result<(StatusCode, Json<SubmitFreeBetResponse>)> {
    if !valid_stake(input.stake) {
        return Err(Error::bad("Enter a positive free bet stake up to £10,000."));
    }
    if input.count == 0 || input.count > MAX_BATCH_COUNT {
        return Err(Error::bad("Count must be between 1 and 20."));
    }
    if input.note.len() > 4_000 {
        return Err(Error::bad("Keep notes within 4,000 bytes."));
    }
    let idempotency_key =
        resolve_idempotency_key(&headers, input.idempotency_key.as_deref())?;

    let league = input
        .league
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let plan = Plan {
        league,
        due: input.due,
        offer_id: None,
        filters: Filters {
            min_back: input.min_odds,
            max_back: input.max_odds,
            max_liability: None,
            min_liquidity: None,
        },
        free_stake_returned: input.stake_returned,
    };

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;

    if let Some(ref key) = idempotency_key
        && let Some(receipt) = store::get::<IdempotencyReceipt>(&tx, IDEMPOTENCY_KIND, key)?
    {
        return Ok((
            StatusCode::OK,
            Json(SubmitFreeBetResponse {
                duplicate: true,
                count: receipt.free_bets.len(),
                free_bets: receipt.free_bets,
            }),
        ));
    }

    let (book_id, book) = resolve_active_book(&tx, &input.book)?;
    let base_title = match input.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            if custom.len() > 200 {
                return Err(Error::bad("Title must be 200 bytes or fewer."));
            }
            custom.to_owned()
        }
        None => format!("{} {} free bet", book.name, format_stake_label(input.stake)),
    };

    let offer_group = tasks::normalise_offer_group(input.offer_group.as_deref())?;
    let offer_label = tasks::normalise_offer_label(input.offer_label.as_deref())?;
    let total = u16::from(input.count);
    let mut created = Vec::with_capacity(usize::from(input.count));
    for idx in 1..=input.count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(&base_title, Mode::Freebet, idx, input.count, total),
            mode: Mode::Freebet,
            stake: Some(input.stake),
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: input.note.clone(),
            plan: plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let details = Details::load(&tx, task)?;
        details.require_single_in(&tx)?;
        let id = store::id();
        store::put(&tx, "task", &id, &details.task)?;
        created.push(to_record(id, book.name.clone(), &details.task));
    }

    if let Some(ref key) = idempotency_key {
        let receipt = IdempotencyReceipt {
            free_bets: created.clone(),
        };
        store::put(&tx, IDEMPOTENCY_KIND, key, &receipt)?;
    }

    tx.commit()?;
    Ok((
        StatusCode::CREATED,
        Json(SubmitFreeBetResponse {
            duplicate: false,
            count: created.len(),
            free_bets: created,
        }),
    ))
}

/// HTTP handler for `GET /api/v1/free-bets`; lists pending free-bet to-dos ordered by due date.
pub async fn list_free_bets(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let books_map: std::collections::HashMap<String, String> = store::list::<Book>(&db, "book")?
        .into_iter()
        .map(|row| (row.id, row.value.name))
        .collect();
    let mut items: Vec<FreeBetRecord> = store::list::<Task>(&db, "task")?
        .into_iter()
        .filter(|row| row.value.mode == Mode::Freebet)
        .map(|row| {
            let book_name = books_map
                .get(&row.value.book)
                .cloned()
                .unwrap_or_else(|| row.value.book.clone());
            to_record(row.id, book_name, &row.value)
        })
        .collect();
    items.sort_by(|a, b| {
        a.due
            .unwrap_or(NaiveDate::MAX)
            .cmp(&b.due.unwrap_or(NaiveDate::MAX))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    Ok(Json(json!({
        "count": items.len(),
        "free_bets": items,
    })))
}

/// Active bookmaker summary returned by `GET /api/v1/bookmakers`.
#[derive(Serialize)]
struct ExternalBookmaker {
    id: String,
    name: String,
    category: Category,
    balance: Option<f64>,
    free_bet_balance: Option<f64>,
    balance_updated_at: Option<DateTime<Utc>>,
    has_credentials: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    welcome_offer: Option<books::WelcomeOffer>,
}

/// Resolves any saved bookmaker by ID or display name (including gubbed/prospective for balances or credentials).
fn resolve_any_book(db: &Connection, query: &str) -> Result<(String, Book)> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 120 {
        return Err(Error::bad("Provide a valid bookmaker ID or name."));
    }
    if let Some(book) = store::get::<Book>(db, "book", trimmed)? {
        return Ok((trimmed.to_owned(), book));
    }
    let wanted_lower = trimmed.to_ascii_lowercase();
    let wanted_norm = normalise_book_token(trimmed);
    let all = store::list::<Book>(db, "book")?;
    let row = all
        .into_iter()
        .find(|row| {
            row.id.eq_ignore_ascii_case(&wanted_lower)
                || row.value.name.eq_ignore_ascii_case(&wanted_lower)
                || (!wanted_norm.is_empty()
                    && (normalise_book_token(&row.id) == wanted_norm
                        || normalise_book_token(&row.value.name) == wanted_norm))
        })
        .ok_or(Error(
            StatusCode::NOT_FOUND,
            "Bookmaker not found. Call GET /api/v1/bookmakers to list valid bookmaker IDs.",
        ))?;
    Ok((row.id, row.value))
}

fn require_credentials_scope(db: &Connection) -> Result<()> {
    if !settings::read(db)?.external_api_allow_credentials {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Bookmaker credential access via API is disabled in Settings.",
        ));
    }
    Ok(())
}

/// HTTP handler for `GET /api/v1/bookmakers`; lists active (non-gubbed) bookmakers with balance and vault summaries.
pub async fn list_bookmakers(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let balances = books::all_balances(&db)?;
    let welcomes = books::all_welcome_offers(&db)?;
    let mut items: Vec<ExternalBookmaker> = store::list::<Book>(&db, "book")?
        .into_iter()
        .filter(|row| books::active(&db, &row.id).is_ok())
        .map(|row| {
            let bal = balances.get(&row.id);
            let has_credentials = books::read_credentials(&app.secrets, &row.id)
                .ok()
                .flatten()
                .is_some();
            let welcome_offer = welcomes.get(&row.id).cloned();
            ExternalBookmaker {
                id: row.id,
                category: Category::from(&row.value.status),
                name: row.value.name,
                balance: bal.map(|b| b.balance_pence as f64 / 100.0),
                free_bet_balance: bal
                    .and_then(|b| b.free_bet_pence)
                    .map(|p| p as f64 / 100.0),
                balance_updated_at: bal.map(|b| b.updated_at),
                has_credentials,
                welcome_offer,
            }
        })
        .collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    Ok(Json(json!({
        "count": items.len(),
        "bookmakers": items,
    })))
}

/// HTTP handler for `GET /api/v1/balances`; lists recorded balances across all bookmakers with totals.
pub async fn list_balances(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let all_books: std::collections::HashMap<String, Book> = store::list::<Book>(&db, "book")?
        .into_iter()
        .map(|row| (row.id, row.value))
        .collect();
    let balances = books::all_balances(&db)?;
    let mut total_pence: i64 = 0;
    let mut total_free_pence: i64 = 0;
    let mut items = Vec::with_capacity(balances.len());
    for (id, bal) in balances {
        total_pence = total_pence.saturating_add(bal.balance_pence);
        total_free_pence = total_free_pence.saturating_add(bal.free_bet_pence.unwrap_or(0));
        let name = all_books
            .get(&id)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| id.clone());
        items.push(json!({
            "book": id,
            "book_name": name,
            "balance": bal.balance_pence as f64 / 100.0,
            "balance_pence": bal.balance_pence,
            "free_bet_balance": bal.free_bet_pence.map(|p| p as f64 / 100.0),
            "note": bal.note,
            "updated_at": bal.updated_at,
        }));
    }
    items.sort_by(|a, b| {
        a["book_name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b["book_name"].as_str().unwrap_or("").to_lowercase())
    });
    Ok(Json(json!({
        "count": items.len(),
        "total_balance": total_pence as f64 / 100.0,
        "total_balance_pence": total_pence,
        "total_free_bet_balance": total_free_pence as f64 / 100.0,
        "balances": items,
    })))
}

/// HTTP handler for `GET /api/v1/bookmakers/{id}/balance`; returns a bookmaker's current recorded balance.
pub async fn get_book_balance(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let (book_id, book) = resolve_any_book(&db, &id)?;
    let bal = books::read_balance(&db, &book_id)?;
    Ok(Json(match bal {
        Some(b) => json!({
            "book": book_id,
            "book_name": book.name,
            "recorded": true,
            "balance": b.balance_pence as f64 / 100.0,
            "balance_pence": b.balance_pence,
            "free_bet_balance": b.free_bet_pence.map(|p| p as f64 / 100.0),
            "note": b.note,
            "updated_at": b.updated_at,
        }),
        None => json!({
            "book": book_id,
            "book_name": book.name,
            "recorded": false,
            "balance": null,
            "balance_pence": null,
            "free_bet_balance": null,
            "note": "",
            "updated_at": null,
        }),
    }))
}

/// HTTP handler for `PUT /api/v1/bookmakers/{id}/balance`; records how much is in a bookmaker account.
pub async fn set_book_balance(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<BalanceInput>,
) -> Result<Json<Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, book) = resolve_any_book(&tx, &id)?;
    let saved = books::save_balance(&tx, &book_id, &input)?;
    tx.commit()?;
    Ok(Json(json!({
        "book": book_id,
        "book_name": book.name,
        "balance": saved.balance_pence as f64 / 100.0,
        "balance_pence": saved.balance_pence,
        "free_bet_balance": saved.free_bet_pence.map(|p| p as f64 / 100.0),
        "note": saved.note,
        "updated_at": saved.updated_at,
    })))
}

/// HTTP handler for `GET /api/v1/bookmakers/{id}/credentials`; returns saved bookmaker login credentials when enabled.
pub async fn get_book_credentials(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let db = app.store.open()?;
    require_credentials_scope(&db)?;
    let (book_id, book) = resolve_any_book(&db, &id)?;
    let cred = books::read_credentials(&app.secrets, &book_id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "No login credentials are saved for that bookmaker.",
    ))?;
    Ok(Json(json!({
        "book": book_id,
        "book_name": book.name,
        "username": cred.username,
        "password": cred.password,
        "url": cred.url,
        "notes": cred.notes,
    })))
}

/// HTTP handler for `PUT /api/v1/bookmakers/{id}/credentials`; stores bookmaker login credentials into `secrets.sqlite`.
pub async fn set_book_credentials(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<CredentialsInput>,
) -> Result<StatusCode> {
    let db = app.store.open()?;
    require_credentials_scope(&db)?;
    let (book_id, _) = resolve_any_book(&db, &id)?;
    books::store_credentials(&app.secrets, &book_id, &input)?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `DELETE /api/v1/bookmakers/{id}/credentials`; removes stored bookmaker credentials.
pub async fn delete_book_credentials(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let db = app.store.open()?;
    require_credentials_scope(&db)?;
    let (book_id, _) = resolve_any_book(&db, &id)?;
    books::clear_credentials(&app.secrets, &book_id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Query filters for `GET /api/v1/todos`.
#[derive(Debug, Default, Deserialize)]
pub struct TodoListQuery {
    pub book: Option<String>,
    pub mode: Option<Mode>,
}

/// Full to-do record returned by `/api/v1/todos`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TodoRecord {
    pub id: String,
    pub book: String,
    pub book_name: String,
    pub title: String,
    pub mode: Mode,
    pub format: Format,
    pub stake: Option<f64>,
    pub stake_returned: bool,
    pub due: Option<NaiveDate>,
    pub league: Option<String>,
    pub min_odds: Option<f64>,
    pub max_odds: Option<f64>,
    pub max_liability: Option<f64>,
    pub min_liquidity: Option<f64>,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acca: Option<AccaRules>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mixed_formats: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_label: Option<String>,
}

fn to_todo_record(id: String, book_name: String, task: &Task) -> TodoRecord {
    TodoRecord {
        id,
        book: task.book.clone(),
        book_name,
        title: task.title.clone(),
        mode: task.mode,
        format: task.format,
        stake: task.stake,
        stake_returned: task.plan.free_stake_returned,
        due: task.plan.due,
        league: task.plan.league.clone(),
        min_odds: task.plan.filters.min_back,
        max_odds: task.plan.filters.max_back,
        max_liability: task.plan.filters.max_liability,
        min_liquidity: task.plan.filters.min_liquidity,
        note: task.note.clone(),
        acca: task.acca,
        mixed_formats: task.mixed_formats,
        offer_group: task.offer_group.clone(),
        offer_label: task.offer_label.clone(),
    }
}

/// HTTP handler for `GET /api/v1/todos`; lists all pending to-dos (qualifying and free bets) with optional filters.
pub async fn list_todos(
    State(app): State<Shared>,
    Query(query): Query<TodoListQuery>,
) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let book_filter = match query.book.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(resolve_any_book(&db, raw)?.0),
        None => None,
    };
    let books_map: std::collections::HashMap<String, String> = store::list::<Book>(&db, "book")?
        .into_iter()
        .map(|row| (row.id, row.value.name))
        .collect();
    let mut items: Vec<TodoRecord> = store::list::<Task>(&db, "task")?
        .into_iter()
        .filter(|row| {
            book_filter
                .as_deref()
                .is_none_or(|b| row.value.book == b)
                && query.mode.is_none_or(|m| row.value.mode == m)
        })
        .map(|row| {
            let book_name = books_map
                .get(&row.value.book)
                .cloned()
                .unwrap_or_else(|| row.value.book.clone());
            to_todo_record(row.id, book_name, &row.value)
        })
        .collect();
    items.sort_by(|a, b| {
        let rank = |mode: Mode| match mode {
            Mode::Qualifying => 0u8,
            Mode::Freebet => 1u8,
            Mode::Manual => 2u8,
        };
        a.due
            .unwrap_or(NaiveDate::MAX)
            .cmp(&b.due.unwrap_or(NaiveDate::MAX))
            .then_with(|| rank(a.mode).cmp(&rank(b.mode)))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    Ok(Json(json!({
        "count": items.len(),
        "todos": items,
    })))
}

/// HTTP handler for `GET /api/v1/todos/{id}`; retrieves a single pending to-do.
pub async fn get_todo(State(app): State<Shared>, Path(id): Path<String>) -> Result<Json<TodoRecord>> {
    let db = app.store.open()?;
    let details = tasks::find(&db, &id)?;
    let book_name = store::get::<Book>(&db, "book", &details.task.book)?
        .map(|b| b.name)
        .unwrap_or_else(|| details.task.book.clone());
    Ok(Json(to_todo_record(id, book_name, &details.task)))
}

/// Input payload for `POST /api/v1/todos`.
#[derive(Deserialize)]
pub struct CreateTodoInput {
    book: String,
    mode: Mode,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    stake: Option<f64>,
    #[serde(default = "default_count")]
    count: u8,
    #[serde(default)]
    format: Option<Format>,
    #[serde(default)]
    acca: Option<AccaRules>,
    #[serde(default)]
    stake_returned: bool,
    #[serde(default)]
    due: Option<NaiveDate>,
    #[serde(default)]
    league: Option<String>,
    #[serde(default)]
    min_odds: Option<f64>,
    #[serde(default)]
    max_odds: Option<f64>,
    #[serde(default)]
    max_liability: Option<f64>,
    #[serde(default)]
    min_liquidity: Option<f64>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    offer_label: Option<String>,
}

const TODO_IDEMPOTENCY_KIND: &str = "external_todo_req";

#[derive(Deserialize, Serialize)]
struct TodoIdempotencyReceipt {
    todos: Vec<TodoRecord>,
}

/// HTTP handler for `POST /api/v1/todos`; creates 1–20 qualifying or free-bet to-dos (single or acca) atomically.
pub async fn create_todos(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<CreateTodoInput>,
) -> Result<(StatusCode, Json<Value>)> {
    if !matches!(input.mode, Mode::Qualifying | Mode::Freebet) {
        return Err(Error::bad("Mode must be 'qualifying' or 'freebet'."));
    }
    if input.count == 0 || input.count > MAX_BATCH_COUNT {
        return Err(Error::bad("Count must be between 1 and 20."));
    }
    if input.stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive stake up to £10,000."));
    }
    if input.note.len() > 4_000 {
        return Err(Error::bad("Keep notes within 4,000 bytes."));
    }
    let format = input.format.unwrap_or_else(|| {
        if input.acca.is_some() {
            Format::Accumulator
        } else {
            Format::Single
        }
    });
    if format == Format::Accumulator {
        let Some(rules) = input.acca else {
            return Err(Error::bad("Provide 'acca' rules (legs, min_leg, min_combined) for accumulator to-dos."));
        };
        rules.validate()?;
    }
    let idempotency_key =
        resolve_idempotency_key(&headers, input.idempotency_key.as_deref())?;

    let league = input
        .league
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let plan = Plan {
        league,
        due: input.due,
        offer_id: None,
        filters: Filters {
            min_back: input.min_odds,
            max_back: input.max_odds,
            max_liability: input.max_liability,
            min_liquidity: input.min_liquidity,
        },
        free_stake_returned: input.mode == Mode::Freebet && input.stake_returned,
    };

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(ref key) = idempotency_key
        && let Some(receipt) = store::get::<TodoIdempotencyReceipt>(&tx, TODO_IDEMPOTENCY_KIND, key)?
    {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "duplicate": true,
                "count": receipt.todos.len(),
                "todos": receipt.todos,
            })),
        ));
    }

    let (book_id, book) = resolve_active_book(&tx, &input.book)?;
    let base_title = match input.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            if custom.len() > 200 {
                return Err(Error::bad("Title must be 200 bytes or fewer."));
            }
            custom.to_owned()
        }
        None => {
            let stake_part = input
                .stake
                .map(|s| format!(" {}", format_stake_label(s)))
                .unwrap_or_default();
            let kind = match input.mode {
                Mode::Qualifying => "qualifying bet",
                Mode::Freebet => "free bet",
                Mode::Manual => "bet",
            };
            format!("{}{stake_part} {kind}", book.name)
        }
    };

    let offer_group = tasks::normalise_offer_group(input.offer_group.as_deref())?;
    let offer_label = tasks::normalise_offer_label(input.offer_label.as_deref())?;
    let total = u16::from(input.count);
    let mut created = Vec::with_capacity(usize::from(input.count));
    for idx in 1..=input.count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(&base_title, input.mode, idx, input.count, total),
            mode: input.mode,
            stake: input.stake,
            format,
            acca: if format == Format::Accumulator {
                input.acca
            } else {
                None
            },
            mixed_formats: false,
            note: input.note.clone(),
            plan: plan.clone(),
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        };
        let details = Details::load(&tx, task)?;
        details.require_format_in(&tx, format)?;
        let id = store::id();
        store::put(&tx, "task", &id, &details.task)?;
        created.push(to_todo_record(id, book.name.clone(), &details.task));
    }

    if let Some(ref key) = idempotency_key {
        store::put(
            &tx,
            TODO_IDEMPOTENCY_KIND,
            key,
            &TodoIdempotencyReceipt {
                todos: created.clone(),
            },
        )?;
    }
    tx.commit()?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "duplicate": false,
            "count": created.len(),
            "todos": created,
        })),
    ))
}

/// HTTP handler for `DELETE /api/v1/todos/{id}`; deletes a pending to-do.
pub async fn delete_todo(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existed = store::get::<Task>(&tx, "task", &id)?.is_some();
    if !existed {
        return Err(Error(
            StatusCode::NOT_FOUND,
            "This to-do was already logged or removed.",
        ));
    }
    store::remove(&tx, "task", &id)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// Input payload for `POST /api/v1/bets`.
#[derive(Deserialize)]
pub struct AgentLogBetInput {
    #[serde(default)]
    id: Option<String>,
    book: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    selection: String,
    mode: Mode,
    stake: f64,
    back: f64,
    lay: f64,
    #[serde(default)]
    commission: Option<f64>,
    #[serde(default)]
    stake_returned: bool,
    #[serde(default)]
    exchange: Option<Exchange>,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    fixture: Option<ledger::Fixture>,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    offer_label: Option<String>,
}

/// HTTP handler for `GET /api/v1/bets`; lists up to 100 recent unarchived bets.
pub async fn list_bets(State(app): State<Shared>) -> Result<Json<Value>> {
    let mut bets = store::list::<ledger::Bet>(&app.store.open()?, "bet")?;
    bets.retain(|row| !row.value.archived);
    bets.sort_by_key(|row| std::cmp::Reverse(row.value.logged_at));
    bets.truncate(100);
    Ok(Json(json!({
        "count": bets.len(),
        "bets": bets,
    })))
}

/// HTTP handler for `POST /api/v1/bets`; logs a matched bet and atomically completes any linked to-do.
pub async fn log_bet(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<AgentLogBetInput>,
) -> Result<(StatusCode, Json<Value>)> {
    let (book_id, default_exchange, default_commission) = {
        let db = app.store.open()?;
        let (book_id, _) = resolve_active_book(&db, &input.book)?;
        let cfg = settings::read(&db)?;
        let exchange = input.exchange.unwrap_or(cfg.exchange);
        let commission = input.commission.unwrap_or_else(|| {
            store::get::<f64>(&db, "commission", exchange.key())
                .ok()
                .flatten()
                .unwrap_or(cfg.commission)
        });
        (book_id, exchange, commission)
    };

    let bet_id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => explicit.to_owned(),
        None => match resolve_idempotency_key(&headers, None)? {
            Some(key) => {
                let digest = Sha256::digest(format!("v1-bet:{key}").as_bytes());
                encode_sha256_hex(&digest[..16])
            }
            None => store::id(),
        },
    };

    let task_linked = input.task_id.is_some();
    let logged = ledger::record(
        &app.store,
        ledger::Log {
            id: bet_id.clone(),
            book: book_id.clone(),
            event: input.event,
            selection: input.selection,
            prices: Prices {
                mode: input.mode,
                stake: input.stake,
                back: input.back,
                lay: input.lay,
                commission: default_commission,
                stake_returned: input.stake_returned,
            },
            exchange: default_exchange,
            task_id: input.task_id,
            league: None,
            fixture: input.fixture,
            offer_group: input.offer_group,
            offer_label: input.offer_label,
        },
    )?;

    let status = if logged.already_logged {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        Json(json!({
            "id": bet_id,
            "book": book_id,
            "expected_pence": logged.expected_pence,
            "expected_profit": logged.expected_pence.map(|p| p as f64 / 100.0),
            "already_logged": logged.already_logged,
            "auto_settled": logged.auto_settled,
            "task_completed": task_linked,
        })),
    ))
}

/// Input payload for `POST /api/v1/offers`; creates a linked qualifying + free-bet offer bundle atomically.
#[derive(Deserialize)]
pub struct CreateOfferInput {
    book: String,
    title: String,
    #[serde(default)]
    qualifying_count: u8,
    #[serde(default)]
    qualifying_stake: Option<f64>,
    #[serde(default)]
    qualifying_acca: Option<AccaRules>,
    #[serde(default)]
    qualifying_min_odds: Option<f64>,
    #[serde(default)]
    free_count: u8,
    #[serde(default)]
    free_stake: Option<f64>,
    #[serde(default)]
    free_acca: Option<AccaRules>,
    #[serde(default)]
    free_min_odds: Option<f64>,
    #[serde(default)]
    stake_returned: bool,
    #[serde(default)]
    due: Option<NaiveDate>,
    #[serde(default)]
    league: Option<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    allow_negative_ev: bool,
}

/// HTTP handler for `POST /api/v1/offers`; creates linked qualifying + free-bet to-dos sharing one `offer_group`.
pub async fn create_offer(
    State(app): State<Shared>,
    Json(input): Json<CreateOfferInput>,
) -> Result<(StatusCode, Json<Value>)> {
    let title = input.title.trim();
    if title.is_empty() || title.len() > 200 || input.note.len() > 4_000 {
        return Err(Error::bad("Enter an offer title and keep notes within 4,000 bytes."));
    }
    let total = u16::from(input.qualifying_count) + u16::from(input.free_count);
    if total == 0 || total > u16::from(MAX_BATCH_COUNT) {
        return Err(Error::bad("Include between 1 and 20 total bets in an offer."));
    }
    if input.qualifying_count > 0 && input.qualifying_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive qualifying stake up to £10,000."));
    }
    if input.free_count > 0 && input.free_stake.is_some_and(|s| !valid_stake(s)) {
        return Err(Error::bad("Enter a positive free bet stake up to £10,000."));
    }
    if let Some(acca) = input.qualifying_acca {
        acca.validate()?;
    }
    if let Some(acca) = input.free_acca {
        acca.validate()?;
    }
    let offer_group = match tasks::normalise_offer_group(input.offer_group.as_deref())? {
        Some(custom) => custom,
        None => store::id(),
    };
    let league = input
        .league
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mixed_formats = input.qualifying_count > 0
        && input.free_count > 0
        && input.qualifying_acca.is_some() != input.free_acca.is_some();

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (book_id, book) = resolve_active_book(&tx, &input.book)?;
    let rates = crate::ev::HistoricalRates::load(&tx)?;
    let qual_format = if input.qualifying_acca.is_some() {
        Format::Accumulator
    } else {
        Format::Single
    };
    let free_format = if input.free_acca.is_some() {
        Format::Accumulator
    } else {
        Format::Single
    };
    let ev = crate::ev::evaluate_batch(
        &rates,
        input.qualifying_count,
        input.qualifying_stake,
        qual_format,
        input.free_count,
        input.free_stake,
        free_format,
        input.stake_returned,
    );
    if !input.allow_negative_ev && ev.evaluable && !ev.profitable {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "skipped_negative_ev": true,
                "offer_group": null,
                "title": title,
                "book": book_id,
                "count": 0,
                "ev": ev,
                "todos": [],
            })),
        ));
    }

    let mut created = Vec::with_capacity(usize::from(total));

    let qual_plan = Plan {
        league: league.clone(),
        due: input.due,
        offer_id: None,
        filters: Filters {
            min_back: input.qualifying_min_odds,
            ..Filters::default()
        },
        free_stake_returned: false,
    };
    for i in 1..=input.qualifying_count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(title, Mode::Qualifying, i, input.qualifying_count, total),
            mode: Mode::Qualifying,
            stake: input.qualifying_stake,
            format: qual_format,
            acca: input.qualifying_acca,
            mixed_formats,
            note: input.note.clone(),
            plan: qual_plan.clone(),
            club_id: None,
            offer_group: Some(offer_group.clone()),
            offer_label: Some(title.to_owned()),
        };
        let details = Details::load(&tx, task)?;
        details.require_format_in(&tx, qual_format)?;
        let id = store::id();
        store::put(&tx, "task", &id, &details.task)?;
        created.push(to_todo_record(id, book.name.clone(), &details.task));
    }

    let free_plan = Plan {
        league,
        due: input.due,
        offer_id: None,
        filters: Filters {
            min_back: input.free_min_odds,
            ..Filters::default()
        },
        free_stake_returned: input.stake_returned,
    };
    for i in 1..=input.free_count {
        let task = Task {
            book: book_id.clone(),
            title: tasks::batch_title(title, Mode::Freebet, i, input.free_count, total),
            mode: Mode::Freebet,
            stake: input.free_stake,
            format: free_format,
            acca: input.free_acca,
            mixed_formats,
            note: input.note.clone(),
            plan: free_plan.clone(),
            club_id: None,
            offer_group: Some(offer_group.clone()),
            offer_label: Some(title.to_owned()),
        };
        let details = Details::load(&tx, task)?;
        details.require_format_in(&tx, free_format)?;
        let id = store::id();
        store::put(&tx, "task", &id, &details.task)?;
        created.push(to_todo_record(id, book.name.clone(), &details.task));
    }
    tx.commit()?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "skipped_negative_ev": false,
            "offer_group": offer_group,
            "title": title,
            "book": book_id,
            "count": created.len(),
            "ev": ev,
            "todos": created,
        })),
    ))
}

/// HTTP handler for `GET /api/v1/offers`; returns profit-per-offer rollups across linked qualifying and free bets.
pub async fn list_offers(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let mut bets = store::list::<ledger::Bet>(&db, "bet")?;
    bets.retain(|row| !row.value.archived);
    let pending_tasks = store::list::<Task>(&db, "task")?;
    let offers = ledger::review::summarize_offers(&bets, &pending_tasks);
    let total_net_pence: i64 = offers.iter().map(|o| o.net_pence).sum();
    let completed: Vec<&ledger::review::OfferProfit> =
        offers.iter().filter(|o| o.status == "complete").collect();
    let completed_pence: i64 = completed.iter().map(|o| o.net_pence).sum();
    let avg_completed = if completed.is_empty() {
        None
    } else {
        Some((completed_pence as f64 / completed.len() as f64) / 100.0)
    };
    let rows: Vec<Value> = offers
        .iter()
        .map(|o| {
            json!({
                "offer_group": o.offer_group,
                "title": o.title,
                "book": o.book,
                "qualifying_pence": o.qualifying_pence,
                "qualifying_profit": o.qualifying_pence as f64 / 100.0,
                "freebet_pence": o.freebet_pence,
                "freebet_profit": o.freebet_pence as f64 / 100.0,
                "net_pence": o.net_pence,
                "net_profit": o.net_pence as f64 / 100.0,
                "settled_pence": o.settled_pence,
                "open_pence": o.open_pence,
                "qualifying_bets": o.qualifying_bets,
                "freebet_bets": o.freebet_bets,
                "pending_todos": o.pending_todos,
                "status": o.status,
                "last_activity_at": o.last_activity_at,
            })
        })
        .collect();
    Ok(Json(json!({
        "count": rows.len(),
        "completed_count": completed.len(),
        "total_net_pence": total_net_pence,
        "total_net": total_net_pence as f64 / 100.0,
        "avg_completed_profit": avg_completed,
        "offers": rows,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_sha256_hex_roundtrip() {
        let digest = Sha256::digest(b"dockodds_fb_test_token");
        let hex = encode_sha256_hex(&digest);
        assert_eq!(hex.len(), 64);
        assert_eq!(decode_sha256_hex(&hex), Some(digest.into()));
        assert_eq!(decode_sha256_hex("short"), None);
        assert_eq!(decode_sha256_hex(&"z".repeat(64)), None);
    }

    #[test]
    fn parses_bearer_headers_case_insensitively() {
        let mut headers = HeaderMap::new();
        assert_eq!(extract_bearer(&headers), None);

        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(extract_bearer(&headers), None);

        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer dockodds_fb_1234"),
        );
        assert_eq!(extract_bearer(&headers), Some("dockodds_fb_1234"));
    }

    #[test]
    fn formats_stake_labels_cleanly() {
        assert_eq!(format_stake_label(10.0), "£10");
        assert_eq!(format_stake_label(12.5), "£12.50");
        assert_eq!(format_stake_label(5.25), "£5.25");
    }
}
