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
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::NaiveDate;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    books::{self, Book, Category},
    calculator::Mode,
    server::{App, Error, Result, Shared},
    settings::{self, valid_stake},
    store,
    tasks::{self, Details, Filters, Format, Plan, Task},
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
}

/// HTTP handler for `PUT /api/settings/external-api`; enables or disables the external REST API.
pub async fn set_enabled(
    State(app): State<Shared>,
    Json(input): Json<ToggleInput>,
) -> Result<Json<Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut current = settings::read(&tx)?;
    current.external_api_enabled = input.enabled;
    store::put(&tx, "settings", "default", &current)?;
    tx.commit()?;
    Ok(Json(json!({
        "enabled": current.external_api_enabled,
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
}

/// HTTP handler for `GET /api/v1/bookmakers`; lists active (non-gubbed) bookmakers.
pub async fn list_bookmakers(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let mut items: Vec<ExternalBookmaker> = store::list::<Book>(&db, "book")?
        .into_iter()
        .filter(|row| books::active(&db, &row.id).is_ok())
        .map(|row| ExternalBookmaker {
            id: row.id,
            category: Category::from(&row.value.status),
            name: row.value.name,
        })
        .collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    Ok(Json(json!({
        "count": items.len(),
        "bookmakers": items,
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
