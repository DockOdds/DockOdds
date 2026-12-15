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
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    StartupResult,
    secrets::{Secrets, hash_password, verify_password},
    server::{Error, Result, Shared},
};

/// Session cookie lifetime (12 hours).
const LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
/// Maximum concurrent active browser sessions kept in memory.
const MAX_ACTIVE_SESSIONS: usize = 128;
/// Maximum failed sign-in attempts permitted per rolling 60-second window.
const MAX_LOGIN_ATTEMPTS: usize = 8;

pub struct Auth {
    password_hash: Option<String>,
    gateway_hash: Option<[u8; 32]>,
    secure: bool,
    sessions: Mutex<HashMap<String, Instant>>,
    attempts: Mutex<VecDeque<Instant>>,
}

impl Auth {
    /// Loads password and gateway credentials and verifies at least one access path is active.
    ///
    /// Parameters:
    /// - `secrets`: Private secrets store containing `app-password`.
    /// - `local_settings`: Directory optionally containing `lan-gateway-token`.
    /// - `secure`: Whether to attach the `Secure` attribute to session cookies.
    /// - `local_enabled`: Whether password-free loopback listener is configured.
    ///
    /// Returns:
    /// - `Ok(Auth)` on valid configuration, or a startup error if locked out.
    pub fn new(
        secrets: &Secrets,
        local_settings: &Path,
        secure: bool,
        local_enabled: bool,
    ) -> StartupResult<Self> {
        let env_password = std::env::var("APP_PASSWORD").ok();
        let password_hash = bootstrap_password(secrets, env_password.as_deref())?;
        let gateway_hash = gateway_hash(local_settings)?;
        if password_hash.is_none() && gateway_hash.is_none() && !local_enabled {
            return Err(
                "Set a workspace password (APP_PASSWORD or `dockodds secret set app-password`) or enable local access before starting DockOdds."
                    .into(),
            );
        }
        Ok(Self {
            password_hash,
            gateway_hash,
            secure,
            sessions: Mutex::default(),
            attempts: Mutex::default(),
        })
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

    /// Enforces login rate limits and verifies the submitted workspace password.
    fn check_password(&self, password: &str) -> Result<()> {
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
        if !self
            .password_hash
            .as_deref()
            .is_some_and(|hash| verify_password(hash, password))
        {
            attempts.push_back(Instant::now());
            return Err(Error(
                StatusCode::UNAUTHORIZED,
                "Incorrect workspace password.",
            ));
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
    password: String,
}

/// Verifies workspace password credentials and sets an `HttpOnly` session cookie.
pub async fn login(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> Result<Response> {
    if !web_request(&headers) {
        return Err(Error::bad("Use the workspace sign-in form."));
    }
    let check = app.clone();
    tokio::task::spawn_blocking(move || check.auth.check_password(&input.password))
        .await
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Sign-in failed."))??;
    let cookie = app.auth.start_session()?;
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

/// Reports whether the caller authenticated via gateway token or local listener.
pub async fn session(
    State(app): State<Shared>,
    headers: HeaderMap,
    local: Option<Extension<LocalAccess>>,
) -> Json<Value> {
    Json(json!({ "gateway": app.auth.gateway(&headers), "local": local.is_some() }))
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

        assert!(bootstrap_password(&secrets, Some("too-short")).is_err());

        let first = "first-railway-password-1234";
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
