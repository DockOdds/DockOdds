//! ============================================================================
//! Module:      crate::auth
//! Purpose:     Workspace authentication, session management, and CSRF guard.
//! Details:     Supports Argon2 password sessions with rate limiting, constant-
//!              time LAN gateway token verification, and host-validated
//!              password-free loopback access.
//! ============================================================================

use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rusqlite::TransactionBehavior;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    StartupResult, maintenance,
    secrets::{Secrets, check_password_strength, hash_password, valid_provider_key, verify_password},
    server::{Error, Result, Shared},
    settings::{Currency, Exchange, Settings, Source},
    store,
};

/// Session cookie lifetime (12 hours).
const LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
/// Maximum concurrent active browser sessions kept in memory.
const MAX_ACTIVE_SESSIONS: usize = 128;
/// Maximum failed sign-in attempts permitted per rolling 60-second window.
const MAX_LOGIN_ATTEMPTS: usize = 8;
/// Maximum UTF-8 byte length permitted for a workspace username.
const MAX_USERNAME_BYTES: usize = 64;

#[derive(Default)]
struct Credentials {
    username: Option<String>,
    password_hash: Option<String>,
    open_access: bool,
}

pub struct Auth {
    credentials: RwLock<Credentials>,
    gateway_hash: Option<[u8; 32]>,
    local_enabled: bool,
    require_credentials: bool,
    secure: bool,
    sessions: Mutex<HashMap<String, Instant>>,
    attempts: Mutex<VecDeque<Instant>>,
}

impl Auth {
    /// Loads password, optional username, and gateway credentials.
    ///
    /// If no password, gateway token, or local listener is configured, starts
    /// in first-run setup mode so the user can configure credentials in the browser.
    pub fn new(
        secrets: &Secrets,
        local_settings: &Path,
        secure: bool,
        local_enabled: bool,
    ) -> StartupResult<Self> {
        let on_railway = std::env::var_os("RAILWAY_ENVIRONMENT").is_some();
        Self::new_with_policy(secrets, local_settings, secure, local_enabled, on_railway)
    }

    /// Creates an `Auth` instance with an explicit `require_credentials` policy (e.g. Railway vs local).
    pub fn new_with_policy(
        secrets: &Secrets,
        local_settings: &Path,
        secure: bool,
        local_enabled: bool,
        require_credentials: bool,
    ) -> StartupResult<Self> {
        let env_password = std::env::var("APP_PASSWORD").ok();
        let password_hash = bootstrap_password(secrets, env_password.as_deref())?;
        let username = secrets.get("app-username")?;
        let open_access = !require_credentials
            && password_hash.is_none()
            && secrets.get("app-open-access")?.as_deref() == Some("true");
        let gateway_hash = gateway_hash(local_settings)?;
        Ok(Self {
            credentials: RwLock::new(Credentials {
                username,
                password_hash,
                open_access,
            }),
            gateway_hash,
            local_enabled,
            require_credentials,
            secure,
            sessions: Mutex::default(),
            attempts: Mutex::default(),
        })
    }

    /// Acquires a read guard on stored credentials, recovering if poisoned.
    fn read_credentials(&self) -> RwLockReadGuard<'_, Credentials> {
        self.credentials
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Acquires a write guard on stored credentials, recovering if poisoned.
    fn write_credentials(&self) -> RwLockWriteGuard<'_, Credentials> {
        self.credentials
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns `true` when first-run browser setup is required before entering the workspace.
    pub fn needs_setup(&self) -> bool {
        let creds = self.read_credentials();
        creds.password_hash.is_none()
            && !creds.open_access
            && self.gateway_hash.is_none()
            && !self.local_enabled
    }

    /// Returns `true` when the user opted into password-free workspace access.
    pub fn is_open_access(&self) -> bool {
        self.read_credentials().open_access
    }

    /// Returns `true` when a workspace username is configured alongside the password.
    pub fn username_required(&self) -> bool {
        self.read_credentials().username.is_some()
    }

    /// Acquires the session table mutex, recovering gracefully if previously poisoned.
    fn lock_sessions(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Checks whether the request carries a valid constant-time LAN gateway token.
    fn gateway(&self, headers: &HeaderMap) -> bool {
        let Some(expected) = self.gateway_hash else {
            return false;
        };
        headers
            .get("x-matchedbetter-lan-token")
            .is_some_and(|token| {
                token.len() == 64
                    && bool::from(Sha256::digest(token.as_bytes())[..].ct_eq(&expected))
            })
    }

    /// Checks whether the request carries a live session cookie.
    fn signed_in(&self, headers: &HeaderMap) -> bool {
        session_cookie(headers).is_some_and(|token| {
            self.lock_sessions()
                .get(token)
                .is_some_and(|expiry| *expiry > Instant::now())
        })
    }

    /// Enforces login rate limits and verifies the submitted username and workspace password.
    fn check_password(&self, username: &str, password: &str) -> Result<()> {
        let mut attempts = self.attempts.try_lock().map_err(|_| {
            Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Sign-in is already in progress.",
            )
        })?;
        attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
        if attempts.len() >= MAX_LOGIN_ATTEMPTS {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Wait a minute, then try again.",
            ));
        }
        let (expected_user, expected_hash) = {
            let creds = self.read_credentials();
            (creds.username.clone(), creds.password_hash.clone())
        };
        let password_ok = expected_hash
            .as_deref()
            .is_some_and(|hash| verify_password(hash, password));
        let user_ok = match expected_user.as_deref() {
            Some(expected) => {
                let lhs = Sha256::digest(username.trim().to_ascii_lowercase().as_bytes());
                let rhs = Sha256::digest(expected.to_ascii_lowercase().as_bytes());
                bool::from(lhs[..].ct_eq(&rhs[..]))
            }
            None => true,
        };
        if !password_ok || !user_ok {
            attempts.push_back(Instant::now());
            let message = if expected_user.is_some() {
                "Incorrect username or workspace password."
            } else {
                "Incorrect workspace password."
            };
            return Err(Error(StatusCode::UNAUTHORIZED, message));
        }
        Ok(())
    }

    /// Prunes expired sessions, enforces the session cap, and mints a new session cookie.
    fn start_session(&self) -> Result<String> {
        let mut sessions = self.lock_sessions();
        let now = Instant::now();
        sessions.retain(|_, expiry| *expiry > now);
        if sessions.len() >= MAX_ACTIVE_SESSIONS {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many active sessions.",
            ));
        }
        let token = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        sessions.insert(token.clone(), now + LIFETIME);
        Ok(self.cookie(&token, LIFETIME.as_secs()))
    }

    /// Formats a hardened `Set-Cookie` header value for the workspace session.
    fn cookie(&self, token: &str, max_age: u64) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!("mb_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
    }
}

fn bootstrap_password(
    secrets: &Secrets,
    env_password: Option<&str>,
) -> StartupResult<Option<String>> {
    let existing = secrets.get("app-password")?;
    let Some(raw) = env_password.filter(|value| !value.is_empty()) else {
        return Ok(existing);
    };
    if let Some(ref hash) = existing
        && verify_password(hash, raw)
    {
        return Ok(existing);
    }
    let hash = hash_password(raw)?;
    secrets.save("app-password", Some(&hash))?;
    Ok(Some(hash))
}

fn gateway_hash(directory: &Path) -> StartupResult<Option<[u8; 32]>> {
    let token = match std::fs::read_to_string(directory.join("lan-gateway-token")) {
        Ok(token) => token,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not read the gateway token.".into()),
    };
    let token = token.trim();
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Use 64 hexadecimal characters in the gateway token file.".into());
    }
    Ok(Some(Sha256::digest(token).into()))
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| part.trim().strip_prefix("mb_session="))
}

fn web_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-matched-better")
        .is_some_and(|value| value == "web")
}

/// Middleware enforcing authentication and the `x-matched-better: web` CSRF header.
pub async fn require(State(app): State<Shared>, request: Request, next: Next) -> Response {
    if request.extensions().get::<LocalAccess>().is_none()
        && !app.auth.is_open_access()
        && !app.auth.signed_in(request.headers())
        && !app.auth.gateway(request.headers())
    {
        return Error(StatusCode::UNAUTHORIZED, "Sign in to open this workspace.").into_response();
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) && !web_request(request.headers()) {
        return Error(StatusCode::FORBIDDEN, "Submit changes from the workspace.").into_response();
    }
    next.run(request).await
}

#[derive(Deserialize)]
pub struct Login {
    #[serde(default)]
    username: String,
    password: String,
}

#[derive(Deserialize)]
pub struct SetupInput {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    currency: Currency,
    #[serde(default)]
    exchange: Exchange,
    commission: Option<f64>,
    #[serde(default)]
    provider: Source,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    auto_log_profit: bool,
}

/// Reports whether first-run setup is required and whether credentials are required.
pub async fn setup_status(State(app): State<Shared>) -> Json<Value> {
    Json(json!({
        "setup_required": app.auth.needs_setup(),
        "username_required": app.auth.username_required(),
        "credentials_required": app.auth.require_credentials,
    }))
}

/// One-time first-run setup handler for `POST /api/setup`.
///
/// Configures the initial username, Argon2 workspace password, currency, and
/// core matching preferences, then starts an authenticated browser session.
pub async fn complete_setup(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<SetupInput>,
) -> Result<Response> {
    if !web_request(&headers) {
        return Err(Error::bad("Use the workspace setup form."));
    }
    if !app.auth.needs_setup() {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Workspace setup has already been completed.",
        ));
    }
    let username = input.username.trim().to_owned();
    if username.len() > MAX_USERNAME_BYTES || username.chars().any(char::is_control) {
        return Err(Error::bad("Keep the username within 64 characters."));
    }
    if app.auth.require_credentials && username.is_empty() {
        return Err(Error::bad(
            "Enter a username before finishing cloud workspace setup.",
        ));
    }
    let commission = input
        .commission
        .unwrap_or_else(|| input.exchange.default_commission());
    if !commission.is_finite() || !(0.0..100.0).contains(&commission) {
        return Err(Error::bad(
            "Enter an exchange commission between 0 and 99.99%.",
        ));
    }
    let api_key = input.api_key.trim().to_owned();
    if !api_key.is_empty() && input.provider.key_name().is_some() && !valid_provider_key(&api_key) {
        return Err(Error::bad(
            "Enter a valid API key without spaces or line breaks.",
        ));
    }
    let password = input.password;
    if app.auth.require_credentials {
        if password.is_empty() {
            return Err(Error::bad(
                "Enter a strong password before finishing cloud workspace setup.",
            ));
        }
        check_password_strength(&password, Some(&username)).map_err(Error::bad)?;
    }
    let hash = if password.is_empty() {
        None
    } else {
        let hashed = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Setup failed."))?
            .map_err(|_| Error::bad("Keep the workspace password within 256 bytes."))?;
        Some(hashed)
    };

    let mut creds = app.auth.write_credentials();
    if creds.password_hash.is_some()
        || creds.open_access
        || app.auth.gateway_hash.is_some()
        || app.auth.local_enabled
    {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Workspace setup has already been completed.",
        ));
    }
    let stored_username = if hash.is_some() && !username.is_empty() {
        Some(username)
    } else {
        None
    };
    app.secrets.save("app-username", stored_username.as_deref())?;
    app.secrets.save("app-password", hash.as_deref())?;
    app.secrets
        .save("app-open-access", if hash.is_none() { Some("true") } else { None })?;
    if !api_key.is_empty()
        && let Some(key_name) = input.provider.key_name()
    {
        app.secrets.save(key_name, Some(&api_key))?;
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut settings = store::get::<Settings>(&tx, "settings", "default")?.unwrap_or_default();
    settings.currency = input.currency;
    settings.exchange = input.exchange;
    settings.commission = commission;
    store::put(&tx, "settings", "default", &settings)?;
    store::put(
        &tx,
        "settings",
        "football",
        &json!({ "provider": input.provider }),
    )?;
    let mut maint = maintenance::read_config(&tx)?;
    maint.auto_log_profit = input.auto_log_profit;
    store::put(&tx, "settings", "maintenance", &maint)?;
    tx.commit()?;

    let open = hash.is_none();
    creds.username = stored_username;
    creds.password_hash = hash;
    creds.open_access = open;
    drop(creds);

    if open {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let cookie = app.auth.start_session()?;
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

/// Verifies workspace credentials and sets an `HttpOnly` session cookie.
pub async fn login(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> Result<Response> {
    if !web_request(&headers) {
        return Err(Error::bad("Use the workspace sign-in form."));
    }
    let check = app.clone();
    tokio::task::spawn_blocking(move || check.auth.check_password(&input.username, &input.password))
        .await
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Sign-in failed."))??;
    let cookie = app.auth.start_session()?;
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

/// Reports whether the caller authenticated via gateway token, local listener, or open access.
pub async fn session(
    State(app): State<Shared>,
    headers: HeaderMap,
    local: Option<Extension<LocalAccess>>,
) -> Json<Value> {
    Json(json!({
        "gateway": app.auth.gateway(&headers),
        "local": local.is_some(),
        "open": app.auth.is_open_access(),
    }))
}

#[derive(Clone)]
pub struct LocalAccess;

fn extra_local_hosts() -> &'static [String] {
    static HOSTS: OnceLock<Vec<String>> = OnceLock::new();
    HOSTS.get_or_init(|| {
        std::env::var("APP_LOCAL_HOSTS")
            .map(|raw| parse_local_hosts(&raw))
            .unwrap_or_default()
    })
}

fn parse_local_hosts(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|host| is_safe_local_alias(host))
        .collect()
}

fn is_safe_local_alias(host: &str) -> bool {
    let label = host.strip_suffix(".local").unwrap_or(host);
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn is_local_host(host: &str, extras: &[String]) -> bool {
    let lower = host.to_ascii_lowercase();
    matches!(lower.as_str(), "localhost" | "127.0.0.1" | "[::1]")
        || extras.iter().any(|allowed| allowed == &lower)
}

/// Middleware restricting the password-free local listener to loopback and safe host aliases.
pub async fn local_only(mut request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let local = host
        .and_then(|host| host.parse::<axum::http::uri::Authority>().ok())
        .is_some_and(|host| is_local_host(host.host(), extra_local_hosts()));
    if !local {
        return StatusCode::FORBIDDEN.into_response();
    }
    request.extensions_mut().insert(LocalAccess);
    next.run(request).await
}

/// Invalidates the caller's session token and clears the session cookie.
pub async fn logout(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if let Some(token) = session_cookie(&headers) {
        app.auth.lock_sessions().remove(token);
    }
    (
        [(header::SET_COOKIE, app.auth.cookie("", 0))],
        StatusCode::NO_CONTENT,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn extracts_session_cookie_and_checks_web_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=light; mb_session=abc123; other=1"),
        );
        assert_eq!(session_cookie(&headers), Some("abc123"));
        assert!(!web_request(&headers));

        headers.insert("x-matched-better", HeaderValue::from_static("web"));
        assert!(web_request(&headers));
    }

    #[test]
    fn validates_gateway_token_file_and_header() {
        let dir = std::env::temp_dir().join(format!("dockodds-auth-{}", crate::store::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = "a".repeat(64);
        std::fs::write(dir.join("lan-gateway-token"), &token).unwrap();

        let secrets = Secrets::open(&dir).unwrap();
        let auth = Auth::new(&secrets, &dir, false, false).unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            "x-matchedbetter-lan-token",
            HeaderValue::from_str(&token).unwrap(),
        );
        assert!(auth.gateway(&headers));

        headers.insert(
            "x-matchedbetter-lan-token",
            HeaderValue::from_str(&"b".repeat(64)).unwrap(),
        );
        assert!(!auth.gateway(&headers));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn allows_only_loopback_and_safe_single_label_or_dot_local_aliases() {
        let extras = parse_local_hosts("my-app, my-app.local, evil.example.com, -bad, a.b.local");
        assert_eq!(extras, vec!["my-app", "my-app.local"]);
        assert!(is_local_host("localhost", &extras));
        assert!(is_local_host("my-app", &extras));
        assert!(is_local_host("MY-APP.local", &extras));
        assert!(!is_local_host("evil.example.com", &extras));
        assert!(!is_local_host("other", &extras));
    }

    #[test]
    fn bootstraps_and_rotates_workspace_password_from_env() {
        let dir = std::env::temp_dir().join(format!("dockodds-auth-env-{}", crate::store::id()));
        let secrets = Secrets::open(&dir).unwrap();

        assert!(bootstrap_password(&secrets, Some(&"x".repeat(257))).is_err());

        let first = "short";
        let hash1 = bootstrap_password(&secrets, Some(first)).unwrap().unwrap();
        assert!(verify_password(&hash1, first));

        // Same password reuses existing hash without re-hashing.
        let hash_same = bootstrap_password(&secrets, Some(first)).unwrap().unwrap();
        assert_eq!(hash_same, hash1);

        // Removing env var preserves the stored hash.
        let hash_kept = bootstrap_password(&secrets, None).unwrap().unwrap();
        assert_eq!(hash_kept, hash1);

        // Changing env var rotates the stored hash.
        let second = "second-railway-password-5678";
        let hash2 = bootstrap_password(&secrets, Some(second)).unwrap().unwrap();
        assert!(verify_password(&hash2, second));
        assert!(!verify_password(&hash2, first));

        let _ = std::fs::remove_dir_all(dir);
    }
}
