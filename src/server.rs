//! ============================================================================
//! Module:      crate::server
//! Purpose:     Axum router composition, error mapping, and HTTP security headers.
//! Details:     Assembles public and authenticated API routes, enforces a 32 KiB
//!              JSON body limit, and attaches strict CSP and no-store headers to
//!              every response.
//! ============================================================================

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde_json::json;

use crate::{
    auth::Auth, books, calculator, calculators, clubs, daily_offers, deposits, ev, external_api,
    gmail, ledger, maintenance, odds, overall, profiles, secrets::Secrets, settings, store::Store,
    tasks, transfer,
};

/// Maximum request body size accepted by the HTTP API (32 KiB).
const MAX_BODY_BYTES: usize = 32 * 1024;

/// Strict Content Security Policy disallowing inline scripts, inline styles, and external hosts.
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub struct App {
    pub store: Store,
    pub secrets: Secrets,
    pub auth: Auth,
    pub external_api: external_api::ExternalApi,
    pub gmail: gmail::Gmail,
    pub refresh: odds::refresh::Refresh,
    pub maintenance: maintenance::Maintenance,
}

pub type Shared = Arc<App>;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);

impl Error {
    /// Creates an HTTP 400 Bad Request error with a static user-facing message.
    pub fn bad(message: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, message)
    }

    /// Creates a generic HTTP 500 error without exposing internal SQLite or JSON details.
    fn storage() -> Self {
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The workspace data could not be loaded or saved.",
        )
    }
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::storage()
    }
}

impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::storage()
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

/// Constructs the complete Axum router with auth middleware, body caps, and security headers.
pub fn routes(app: Shared) -> Router {
    let private = Router::new()
        .route("/api/session", get(crate::auth::session))
        .route("/api/logout", post(crate::auth::logout))
        .route("/api/profiles", get(profiles::list).post(profiles::create))
        .route("/api/profiles/select", post(profiles::select))
        .route(
            "/api/profiles/{id}",
            put(profiles::rename).delete(profiles::remove),
        )
        .route("/api/overall", get(overall::report))
        .route("/api/overall/visibility", put(overall::save_visibility))
        .route(
            "/api/overall/bets/bulk-visibility",
            put(overall::bulk_bet_visibility),
        )
        .route(
            "/api/overall/bets/{profile_id}/{bet_id}/visibility",
            put(overall::set_bet_visibility),
        )
        .route("/api/books", get(books::list).post(books::add))
        .route("/api/books/directory", get(books::directory))
        .route("/api/books/availability", get(odds::availability::list))
        .route("/api/books/{id}", put(books::edit))
        .route("/api/books/{id}/link", put(odds::availability::link))
        .route("/api/books/{id}/balance", put(books::put_balance))
        .route(
            "/api/exchanges/{id}/balance",
            put(deposits::put_exchange_balance),
        )
        .route("/api/deposits", get(deposits::list).post(deposits::record))
        .route("/api/deposits/{id}", delete(deposits::remove))
        .route(
            "/api/books/{id}/welcome-offer",
            put(books::put_welcome_offer).delete(books::delete_welcome_offer),
        )
        .route(
            "/api/books/{id}/welcome-offer/start",
            post(books::start_welcome_offer),
        )
        .route(
            "/api/books/{id}/daily-offer",
            put(daily_offers::put_book_daily_offer).delete(daily_offers::delete_book_daily_offer),
        )
        .route("/api/daily-offers", get(daily_offers::list))
        .route(
            "/api/daily-offers/{id}/done",
            post(daily_offers::mark_done).delete(daily_offers::undo_done),
        )
        .route("/api/daily-offers/{id}/bets", post(daily_offers::add_bets))
        .route("/api/calculate", post(calculator::run))
        .route("/api/calculators", post(calculators::run))
        .route("/api/tasks", get(tasks::list).post(tasks::add))
        .route("/api/tasks/batch", post(tasks::add_batch))
        .route("/api/tasks/ev", get(ev::show))
        .route("/api/tasks/validate-ev", post(ev::validate_and_prune))
        .route("/api/tasks/{id}", delete(tasks::remove))
        .route("/api/tasks/{id}/offer", put(tasks::link_offer))
        .route("/api/tasks/{id}/stake", put(tasks::update_stake))
        .route("/api/clubs", get(clubs::list).post(clubs::add))
        .route("/api/clubs/{id}", delete(clubs::remove))
        .route("/api/clubs/{id}/run", post(clubs::run_now))
        .route("/api/gmail", get(gmail::status))
        .route("/api/gmail/enabled", put(gmail::set_enabled))
        .route(
            "/api/gmail/imap",
            put(gmail::save_imap).delete(gmail::remove_imap),
        )
        .route("/api/gmail/test", post(gmail::test_connection))
        .route("/api/gmail/config", put(gmail::save_config))
        .route("/api/gmail/scan", post(gmail::scan))
        .route("/api/gmail/offers/{id}/add-todo", post(gmail::add_todo))
        .route(
            "/api/gmail/offers/{id}/delete-email",
            post(gmail::delete_email),
        )
        .route("/api/gmail/offers/{id}/dismiss", post(gmail::dismiss))
        .route("/api/bets", get(ledger::list).post(ledger::log))
        .route("/api/bets/acca", post(ledger::accas::log))
        .route("/api/ledger", get(ledger::review::report))
        .route("/api/bets/{id}/settlement", put(ledger::review::settle))
        .route("/api/bets/{id}/visibility", put(overall::set_active_bet_visibility))
        .route("/api/bets/{id}/offer", put(ledger::review::link_offer))
        .route(
            "/api/bets/{id}/withdrawals/{venue}",
            put(ledger::review::withdraw),
        )
        .route("/api/matches", post(odds::list))
        .route("/api/accas", post(odds::accas::list))
        .route("/api/matches/select", post(odds::select))
        .route("/api/matches/refresh", post(odds::refresh::prepare))
        .route("/api/matches/refresh/confirm", post(odds::refresh::confirm))
        .route("/api/matches/refresh/live", post(odds::refresh::live))
        .route("/api/settings", get(settings::show).put(settings::save))
        .route("/api/settings/provider", put(settings::save_provider))
        .route(
            "/api/settings/auto-refresh",
            put(settings::save_auto_refresh),
        )
        .route(
            "/api/settings/matched-exchange",
            put(settings::save_matched_exchange),
        )
        .route("/api/settings/sports", put(settings::save_sports))
        .route("/api/settings/sports/reset", post(settings::reset_sports))
        .route("/api/settings/theme", put(settings::save_theme))
        .route("/api/settings/theme/reset", post(settings::reset_theme))
        .route("/api/settings/api-limits", put(settings::save_api_limits))
        .route(
            "/api/settings/external-api",
            put(external_api::set_enabled),
        )
        .route(
            "/api/settings/external-api/token",
            post(external_api::generate_token).delete(external_api::revoke_token),
        )
        .route(
            "/api/maintenance",
            get(maintenance::show).put(maintenance::save),
        )
        .route("/api/data/export", get(transfer::export_json))
        .route("/api/data/export/bets.csv", get(transfer::export_bets_csv))
        .route(
            "/api/data/import",
            post(transfer::import_json).layer(DefaultBodyLimit::max(transfer::MAX_IMPORT_BODY_BYTES)),
        )
        .route(
            "/api/data/import/bets-csv",
            post(transfer::import_bets_csv)
                .layer(DefaultBodyLimit::max(transfer::MAX_IMPORT_BODY_BYTES)),
        )
        .route(
            "/api/settings/keys/{source}",
            put(settings::save_key).delete(settings::remove_key),
        )
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            crate::auth::require,
        ));

    let external = Router::new()
        .route(
            "/api/v1/free-bets",
            get(external_api::list_free_bets).post(external_api::submit_free_bets),
        )
        .route(
            "/api/v1/todos",
            get(external_api::list_todos).post(external_api::create_todos),
        )
        .route("/api/v1/ev", get(ev::show))
        .route("/api/v1/todos/validate-ev", post(ev::validate_and_prune))
        .route(
            "/api/v1/todos/{id}",
            get(external_api::get_todo).delete(external_api::delete_todo),
        )
        .route("/api/v1/todos/{id}/offer", put(tasks::link_offer))
        .route("/api/v1/todos/{id}/stake", put(tasks::update_stake))
        .route(
            "/api/v1/offers",
            get(external_api::list_offers).post(external_api::create_offer),
        )
        .route("/api/v1/bookmakers", get(external_api::list_bookmakers))
        .route("/api/v1/balances", get(external_api::list_balances))
        .route(
            "/api/v1/bookmakers/{id}/balance",
            get(external_api::get_book_balance).put(external_api::set_book_balance),
        )
        .route(
            "/api/v1/exchanges/{id}/balance",
            put(deposits::put_exchange_balance),
        )
        .route("/api/v1/deposits", get(deposits::list).post(deposits::record))
        .route("/api/v1/deposits/{id}", delete(deposits::remove))
        .route(
            "/api/v1/bookmakers/{id}/daily-offer",
            put(daily_offers::put_book_daily_offer).delete(daily_offers::delete_book_daily_offer),
        )
        .route("/api/v1/daily-offers", get(daily_offers::list))
        .route(
            "/api/v1/daily-offers/{id}/done",
            post(daily_offers::mark_done).delete(daily_offers::undo_done),
        )
        .route("/api/v1/daily-offers/{id}/bets", post(daily_offers::add_bets))
        .route(
            "/api/v1/bets",
            get(external_api::list_bets).post(external_api::log_bet),
        )
        .route("/api/v1/bets/{id}/offer", put(ledger::review::link_offer))
        .route("/api/v1/calculators", post(calculators::run))
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            external_api::require_bearer,
        ));

    Router::new()
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .route("/theme.css", get(settings::theme_css))
        .route("/api/setup/status", get(crate::auth::setup_status))
        .route("/api/setup", post(crate::auth::complete_setup))
        .route("/api/login", post(crate::auth::login))
        .merge(crate::web::routes())
        .merge(private)
        .merge(external)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn(response_headers))
        .with_state(app)
}

/// Middleware attaching strict security and `Cache-Control: no-store` headers to every response.
async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{secrets::hash_password, store};
    use chrono::{Duration, Utc};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use tokio::net::TcpListener;

    struct TestServer {
        base: String,
        dir: PathBuf,
        store: Store,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.handle.abort();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn spawn_test_server(password: &str) -> TestServer {
        let dir = std::env::temp_dir().join(format!("dockodds-http-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let secrets = Secrets::open(&dir).unwrap();
        secrets
            .save("app-password", Some(&hash_password(password).unwrap()))
            .unwrap();
        let auth = Auth::new(&secrets, &dir, false, false).unwrap();
        let refresh = odds::refresh::Refresh::new().unwrap();
        let app = Arc::new(App {
            store: store.clone(),
            secrets,
            auth,
            external_api: external_api::ExternalApi::default(),
            gmail: gmail::Gmail::new(),
            refresh,
            maintenance: maintenance::Maintenance::from_env().unwrap(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, routes(app)).await.unwrap();
        });
        TestServer {
            base: format!("http://{addr}"),
            dir,
            store,
            handle,
        }
    }

    async fn sign_in(client: &reqwest::Client, base: &str, password: &str) -> String {
        let response = client
            .post(format!("{base}/api/login"))
            .header("x-matched-better", "web")
            .json(&json!({ "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn security_headers_and_auth_guards_protect_routes() {
        let password = "integration-test-password-123";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();

        let health = client.get(format!("{}/healthz", server.base)).send().await.unwrap();
        assert_eq!(health.status(), StatusCode::NO_CONTENT);
        assert_eq!(health.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(health.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");
        assert!(health.headers().get(header::CONTENT_SECURITY_POLICY).is_some());

        let unauth = client.get(format!("{}/api/settings", server.base)).send().await.unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let no_header = client
            .post(format!("{}/api/login", server.base))
            .json(&json!({ "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_header.status(), StatusCode::BAD_REQUEST);

        let wrong_pw = client
            .post(format!("{}/api/login", server.base))
            .header("x-matched-better", "web")
            .json(&json!({ "password": "wrong-password-long-enough" }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_pw.status(), StatusCode::UNAUTHORIZED);

        let cookie = sign_in(&client, &server.base, password).await;

        let csrf_blocked = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(csrf_blocked.status(), StatusCode::FORBIDDEN);

        let logout = client
            .post(format!("{}/api/logout", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(logout.status(), StatusCode::NO_CONTENT);

        let after_logout = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn end_to_end_matched_betting_flow_on_cached_odds() {
        let password = "integration-test-password-456";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let now = Utc::now();
        let snapshot = json!({
            "fetched_at": now,
            "events": [{
                "id": "fx-ready",
                "home_team": "Arsenal",
                "away_team": "Chelsea",
                "commence_time": now + Duration::hours(4),
                "bookmakers": [
                    {
                        "key": "coral",
                        "last_update": now,
                        "markets": [{
                            "key": "h2h",
                            "last_update": now,
                            "outcomes": [{ "name": "Arsenal", "price": 3.1, "last_update": now, "bet_limit": null }]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": now,
                        "markets": [{
                            "key": "h2h_lay",
                            "last_update": now,
                            "outcomes": [{ "name": "Arsenal", "price": 3.2, "last_update": now, "bet_limit": 40.0 }]
                        }]
                    }
                ]
            }]
        });
        store::put(
            &server.store.open().unwrap(),
            "odds",
            "soccer_epl/coral/smarkets",
            &snapshot,
        )
        .unwrap();

        let task: Value = client
            .post(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Bet £10 free bet",
                "mode": "freebet",
                "stake": 10.0,
                "plan": { "league": "soccer_epl", "filters": { "min_back": 3.0 } }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let task_id = task["id"].as_str().unwrap();

        let board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "task_id": task_id, "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board["matches"].as_array().unwrap().len(), 1);
        assert_eq!(board["matches"][0]["status"], "ready");

        let selected: Value = client
            .post(format!("{}/api/matches/select", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "scope": { "task_id": task_id, "league": "soccer_epl" },
                "event_id": "fx-ready",
                "selection": "Arsenal"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let bet_id = "00000000000000000000000000000099";
        let logged: Value = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": bet_id,
                "book": "coral",
                "task_id": task_id,
                "exchange": "smarkets",
                "league": "soccer_epl",
                "fixture": selected["fixture"],
                "event": selected["event"],
                "selection": selected["selection"],
                "prices": selected["prices"]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(logged["already_logged"], false);

        let tasks_after: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tasks_after.as_array().unwrap().len(), 0);

        let settled = client
            .put(format!("{}/api/bets/{bet_id}/settlement", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "net": 6.45, "bookmaker_withdrawal": 21.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(settled.status(), StatusCode::NO_CONTENT);

        let conflict = client
            .put(format!("{}/api/bets/{bet_id}/settlement", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "net": 1.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);

        let withdrawn = client
            .put(format!("{}/api/bets/{bet_id}/withdrawals/bookmaker", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(withdrawn.status(), StatusCode::NO_CONTENT);

        let ledger: Value = client
            .get(format!("{}/api/ledger", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ledger["realised_pence"], 645);
        assert_eq!(ledger["pending_withdrawal_pence"], 0);
        assert_eq!(ledger["withdrawn"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn refresh_requires_confirmation_and_rejects_replay() {
        let password = "integration-test-password-789";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        client
            .put(format!("{}/api/settings/keys/the_odds_api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "key": "synthetic-key-only" }))
            .send()
            .await
            .unwrap();

        let now = Utc::now();
        store::put(
            &server.store.open().unwrap(),
            "odds",
            "soccer_epl/coral/smarkets",
            &json!({ "fetched_at": now, "events": [] }),
        )
        .unwrap();

        let estimate: Value = client
            .post(format!("{}/api/matches/refresh", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(estimate["cost"], 1);
        let id = estimate["id"].as_str().unwrap();

        let confirmed = client
            .post(format!("{}/api/matches/refresh/confirm", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "id": id }))
            .send()
            .await
            .unwrap();
        assert_eq!(confirmed.status(), StatusCode::OK);

        let replayed = client
            .post(format!("{}/api/matches/refresh/confirm", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "id": id }))
            .send()
            .await
            .unwrap();
        assert_eq!(replayed.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn saves_bet_retention_and_auto_logs_profit_by_strategy() {
        let password = "integration-test-password-autolog";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let bad_retention = client
            .put(format!("{}/api/maintenance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "bet_retention_days": 0,
                "auto_log_profit": true,
                "profit_strategy": "fifty_fifty"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_retention.status(), StatusCode::BAD_REQUEST);

        let save = client
            .put(format!("{}/api/maintenance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "bet_retention_days": 45,
                "auto_log_profit": true,
                "profit_strategy": "fifty_fifty"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save.status(), StatusCode::NO_CONTENT);

        let status: Value = client
            .get(format!("{}/api/maintenance", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["config"]["bet_retention_days"], 45);
        assert_eq!(status["config"]["auto_log_profit"], true);
        assert_eq!(status["config"]["profit_strategy"], "fifty_fifty");

        let logged: Value = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": "000000000000000000000000000000f1",
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "league": "soccer_epl",
                "prices": {
                    "back": 4.0, "lay": 4.2, "stake": 10.0, "commission": 0.0, "mode": "qualifying"
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(logged["auto_settled"], true);
        assert_eq!(logged["expected_pence"], -47);

        let report: Value = client
            .get(format!("{}/api/ledger", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(report["open"].as_array().unwrap().len(), 0);
        assert_eq!(report["recent_settled"].as_array().unwrap().len(), 1);
        assert_eq!(report["realised_pence"], -47);
        assert_eq!(report["open_expected_pence"], 0);
    }

    #[tokio::test]
    async fn unlinked_match_board_lists_bookies_with_current_odds_and_links_cleanly() {
        let password = "integration-test-password-similar";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        for payload in [
            json!({ "name": "Coral", "feed": "coral", "category": "good" }),
            json!({ "name": "Sky Bet", "feed": "skybet", "category": "prospective" }),
            json!({ "name": "No Odds Book", "feed": "betfred_uk", "category": "good" }),
            json!({ "name": "Gubbed Book", "feed": "ladbrokes_uk", "category": "gubbed" }),
            json!({ "name": "Midnite", "feed": "", "category": "good" }),
        ] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&payload)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        let now = Utc::now();
        let make_event = |id: &str, book_key: &str| {
            json!({
                "id": id,
                "home_team": "Arsenal",
                "away_team": "Chelsea",
                "commence_time": now + Duration::hours(4),
                "bookmakers": [
                    {
                        "key": book_key,
                        "last_update": now,
                        "markets": [{
                            "key": "h2h",
                            "last_update": now,
                            "outcomes": [{ "name": "Arsenal", "price": 3.1, "last_update": now, "bet_limit": null }]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": now,
                        "markets": [{
                            "key": "h2h_lay",
                            "last_update": now,
                            "outcomes": [{ "name": "Arsenal", "price": 3.2, "last_update": now, "bet_limit": 40.0 }]
                        }]
                    }
                ]
            })
        };

        let db = server.store.open().unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/coral/smarkets",
            &json!({ "fetched_at": now, "events": [make_event("fx-1", "coral")] }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/skybet/smarkets",
            &json!({
                "fetched_at": now,
                "events": [make_event("fx-1", "skybet"), make_event("fx-2", "skybet")]
            }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/ladbrokes_uk/smarkets",
            &json!({ "fetched_at": now, "events": [make_event("fx-1", "ladbrokes_uk")] }),
        )
        .unwrap();

        let board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "midnite", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board["feed_linked"], false);
        assert_eq!(
            board["similar_books"],
            json!([
                { "id": "skybet", "name": "Sky Bet", "fixtures": 2 },
                { "id": "coral", "name": "Coral", "fixtures": 1 }
            ])
        );

        let link = client
            .put(format!("{}/api/books/midnite/link", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "related_to": "coral",
                "league": "soccer_epl",
                "provider": "the_odds_api"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(link.status(), StatusCode::NO_CONTENT);

        let linked_board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "midnite", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(linked_board["feed_linked"], true);
        assert_eq!(linked_board["mapped_from"], "Coral");
        assert_eq!(linked_board["similar_books"], json!([]));
        assert_eq!(linked_board["matches"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sport_selector_filters_next_seven_days_and_supports_configurable_sports() {
        let password = "integration-test-password-sports";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let now = Utc::now();
        let make_event = |id: &str, hours: i64| {
            json!({
                "id": id,
                "home_team": "Team A",
                "away_team": "Team B",
                "commence_time": now + Duration::hours(hours),
                "bookmakers": [
                    {
                        "key": "coral",
                        "last_update": now,
                        "markets": [{
                            "key": "h2h",
                            "last_update": now,
                            "outcomes": [{ "name": "Team A", "price": 3.0, "last_update": now, "bet_limit": null }]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": now,
                        "markets": [{
                            "key": "h2h_lay",
                            "last_update": now,
                            "outcomes": [{ "name": "Team A", "price": 3.1, "last_update": now, "bet_limit": 50.0 }]
                        }]
                    }
                ]
            })
        };

        let db = server.store.open().unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/coral/smarkets",
            &json!({
                "fetched_at": now,
                "events": [make_event("epl-soon", 24), make_event("epl-week", 167), make_event("epl-far", 169)]
            }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "soccer_efl_champ/coral/smarkets",
            &json!({
                "fetched_at": now,
                "events": [make_event("champ-soon", 48)]
            }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "basketball_nba/coral/smarkets",
            &json!({
                "fetched_at": now,
                "events": [make_event("nba-soon", 12)]
            }),
        )
        .unwrap();

        let football_week: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "sport": "football" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(football_week["sport"], "football");
        assert_eq!(football_week["next_3_days"], true);
        let mut fb_ids: Vec<&str> = football_week["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["fixture"]["id"].as_str().unwrap())
            .collect();
        fb_ids.sort();
        assert_eq!(fb_ids, vec!["champ-soon", "epl-soon", "epl-week"]);

        // Only the cross-league treble fits the window. Its exact decimal
        // gap is 3.1^3 - 3^3, even though binary floating point drifts above it.
        let acca_search = |max_gap: f64| {
            client
                .post(format!("{}/api/accas", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({
                    "book": "coral", "sport": "football", "legs": 3,
                    "min_combined": 27.0, "max_gap": max_gap, "max_leg_gap": 0.1
                }))
        };
        let board: Value = acca_search(2.791).send().await.unwrap().json().await.unwrap();
        assert_eq!(board["fixtures"], 3);
        assert_eq!(board["accas"].as_array().unwrap().len(), 1);
        let treble = &board["accas"][0];
        assert_eq!(treble["back"], 27.0);
        assert_eq!(treble["gap"], 2.791);
        assert_eq!(treble["legs"][1]["fixture"]["id"], "champ-soon");
        let tighter: Value = acca_search(2.79).send().await.unwrap().json().await.unwrap();
        assert_eq!(tighter["accas"], json!([]));
        assert_eq!(acca_search(-1.0).send().await.unwrap().status(), StatusCode::BAD_REQUEST);

        let nba_week: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "sport": "basketball" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(nba_week["sport"], "basketball");
        assert_eq!(nba_week["matches"].as_array().unwrap().len(), 1);
        assert_eq!(nba_week["matches"][0]["fixture"]["id"], "nba-soon");

        let mut settings_data: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        settings_data["sports"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id": "",
                "name": "Darts",
                "enabled": true,
                "leagues": [{ "key": "darts_pdc", "name": "PDC" }]
            }));
        let saved_sports = client
            .put(format!("{}/api/settings/sports", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "sports": settings_data["sports"] }))
            .send()
            .await
            .unwrap();
        assert_eq!(saved_sports.status(), StatusCode::OK);

        let updated: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            updated["sports"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == "darts")
        );
    }

    #[tokio::test]
    async fn oddspapi_smarkets_prompts_matched_exchange_and_maps_to_betfair_lay_feed() {
        let password = "integration-test-password-exmap";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let switch_papi = client
            .put(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "provider": "oddspapi",
                "value": {
                    "exchange": "smarkets",
                    "commission": 2.0,
                    "stake": 10.0,
                    "share_linked_blocks": false,
                    "matched_exchange": null
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(switch_papi.status(), StatusCode::NO_CONTENT);

        let now = Utc::now();
        store::put(
            &server.store.open().unwrap(),
            "odds",
            "oddspapi/coral/betfair-ex",
            &json!({
                "fetched_at": now,
                "events": [{
                    "id": "oddspapi:fx-1",
                    "home_team": "Arsenal",
                    "away_team": "Chelsea",
                    "commence_time": now + Duration::hours(6),
                    "bookmakers": [
                        {
                            "key": "coral",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h",
                                "last_update": now,
                                "outcomes": [{ "name": "Arsenal", "price": 3.0, "last_update": now, "bet_limit": null }]
                            }]
                        },
                        {
                            "key": "betfair_ex_uk",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h_lay",
                                "last_update": now,
                                "outcomes": [{ "name": "Arsenal", "price": 3.1, "last_update": now, "bet_limit": 50.0 }]
                            }]
                        }
                    ]
                }]
            }),
        )
        .unwrap();

        let unmapped: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(unmapped["exchange_linked"], false);
        assert_eq!(unmapped["similar_exchanges"][0]["id"], "betfair_ex_uk");
        assert_eq!(unmapped["similar_exchanges"][0]["fixtures"], 1);

        let map_ex = client
            .put(format!("{}/api/settings/matched-exchange", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "matched_exchange": "betfair_ex_uk" }))
            .send()
            .await
            .unwrap();
        assert_eq!(map_ex.status(), StatusCode::NO_CONTENT);

        let mapped: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(mapped["exchange_linked"], true);
        assert_eq!(mapped["feed_linked"], true);
        assert_eq!(mapped["mapped_exchange"], "Betfair Exchange");
        assert_eq!(mapped["matches"].as_array().unwrap().len(), 1);
        // Uses Smarkets 2% commission, not Betfair's 5%
        assert_eq!(mapped["matches"][0]["prices"]["commission"], 2.0);
    }

    #[tokio::test]
    async fn falls_back_to_reference_book_and_related_to_when_book_has_no_stored_odds() {
        let password = "integration-test-password-refbook";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        for payload in [
            json!({ "name": "Coral", "feed": "coral", "category": "good" }),
            json!({ "name": "Midnite", "feed": "midnite", "category": "good" }),
        ] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&payload)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        let now = Utc::now();
        let db = server.store.open().unwrap();
        store::put(
            &db,
            "settings",
            "placement",
            &json!({
                "hours": 24,
                "qualifying": { "min_back": 2.7, "max_back": 4.5 },
                "freebet": { "min_back": 2.7, "max_back": 4.5 },
                "reference_book": "coral"
            }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/coral/smarkets",
            &json!({
                "fetched_at": now,
                "events": [{
                    "id": "fx-low",
                    "home_team": "Arsenal",
                    "away_team": "Chelsea",
                    "commence_time": now + Duration::hours(6),
                    "bookmakers": [
                        {
                            "key": "coral",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h",
                                "last_update": now,
                                "outcomes": [{ "name": "Arsenal", "price": 1.9, "last_update": now, "bet_limit": null }]
                            }]
                        },
                        {
                            "key": "smarkets",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h_lay",
                                "last_update": now,
                                "outcomes": [{ "name": "Arsenal", "price": 1.95, "last_update": now, "bet_limit": 50.0 }]
                            }]
                        }
                    ]
                }]
            }),
        )
        .unwrap();

        let board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "midnite", "sport": "football" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board["mapped_from"], "Coral");
        assert_eq!(board["matches"].as_array().unwrap().len(), 1);
        assert_eq!(board["matches"][0]["fixture"]["id"], "fx-low");
        assert_eq!(board["matches"][0]["links"]["back"]["url"], "https://www.midnite.com/");
    }

    #[tokio::test]
    async fn settings_reports_api_usage_for_configured_providers() {
        let password = "api-usage-test-password-123";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let empty: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(empty["api_usage"].as_array().unwrap().len(), 0);

        for (provider, key) in [
            ("the_odds_api", "test-odds-key"),
            ("oddspapi", "test-papi-key"),
        ] {
            let res = client
                .put(format!("{}/api/settings/keys/{provider}", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "key": key }))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NO_CONTENT);
        }

        let odds_budget = odds::Budget::new(
            &server.store,
            settings::Source::TheOddsApi,
            "test-odds-key",
            500,
        );
        odds_budget.reconcile(Some(490), None).unwrap();
        odds_budget.reserve(3).unwrap();

        let papi_budget = odds::Budget::new(
            &server.store,
            settings::Source::Oddspapi,
            "test-papi-key",
            250,
        );
        papi_budget.reconcile(Some(100), None).unwrap();
        papi_budget.reserve(4).unwrap();

        let both: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let usage = both["api_usage"].as_array().unwrap();
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0]["provider"], "the_odds_api");
        assert_eq!(usage[0]["active"], true);
        assert_eq!(usage[0]["spent"], 3);
        assert_eq!(usage[0]["limit"], 500);
        assert_eq!(usage[0]["remaining"], 487);
        assert!(usage[0]["resets_on"].as_str().unwrap().ends_with("-01"));
        assert!(usage[0]["last_refreshed_at"].is_string());
        assert_eq!(both["api_limits"]["the_odds_api"], 500);
        assert_eq!(both["api_limits"]["oddspapi"], 250);
        assert_eq!(both["quota_resets_on"], usage[0]["resets_on"]);
        assert_eq!(usage[1]["provider"], "oddspapi");
        assert_eq!(usage[1]["active"], false);
        assert_eq!(usage[1]["spent"], 4);
        assert_eq!(usage[1]["limit"], 250);
        assert_eq!(usage[1]["remaining"], 96);

        let remove = client
            .delete(format!("{}/api/settings/keys/oddspapi", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::NO_CONTENT);

        let single: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let usage = single["api_usage"].as_array().unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0]["provider"], "the_odds_api");
    }

    #[tokio::test]
    async fn settings_saves_validates_and_serves_theme_css() {
        let password = "theme-settings-test-password";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let default_css = client
            .get(format!("{}/theme.css", server.base))
            .send()
            .await
            .unwrap();
        assert_eq!(default_css.status(), StatusCode::OK);
        assert!(
            default_css
                .headers()
                .get(header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/css")
        );
        let default_body = default_css.text().await.unwrap();
        assert!(default_body.contains("--banner-start:#16392e;"));

        let bad = client
            .put(format!("{}/api/settings/theme", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "banner_start": "red; body{display:none}" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        let saved: Value = client
            .put(format!("{}/api/settings/theme", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "banner_start": "#0F2E4D",
                "banner_end": "#0A1F36",
                "banner_angle": 135,
                "accent": "#1565C0",
                "background": "#F1F5F9",
                "usage_high": "#0EA5E9",
                "usage_mid": "#F59E0B",
                "usage_low": "#EF4444",
                "usage_warn_pct": 25,
                "usage_smooth": false
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(saved["banner_start"], "#0f2e4d");
        assert_eq!(saved["banner_angle"], 135);
        assert_eq!(saved["usage_warn_pct"], 25);
        assert_eq!(saved["usage_smooth"], false);

        let updated_css = client
            .get(format!("{}/theme.css", server.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(updated_css.contains("--banner-start:#0f2e4d;"));
        assert!(updated_css.contains("--banner-angle:135deg;"));
        assert!(updated_css.contains("--usage-high:#0ea5e9;"));

        let reset: Value = client
            .post(format!("{}/api/settings/theme/reset", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reset["banner_start"], "#16392e");
        assert_eq!(reset["usage_smooth"], true);
    }

    #[tokio::test]
    async fn tasks_batch_creates_multiple_qualifying_and_free_bets_atomically() {
        let password = "tasks-batch-test-password-123";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let zero = client
            .post(format!("{}/api/tasks/batch", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Empty",
                "qualifying_count": 0,
                "free_count": 0
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(zero.status(), StatusCode::BAD_REQUEST);

        let batch: Value = client
            .post(format!("{}/api/tasks/batch", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Bet £10 get £30",
                "qualifying_count": 2,
                "qualifying_stake": 10.0,
                "free_count": 3,
                "free_stake": 10.0,
                "plan": { "free_stake_returned": true }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let rows = batch.as_array().unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["value"]["mode"], "qualifying");
        assert_eq!(rows[0]["value"]["title"], "Bet £10 get £30 — Qualifying 1/2");
        assert_eq!(rows[0]["value"]["plan"]["free_stake_returned"], false);
        assert_eq!(rows[1]["value"]["title"], "Bet £10 get £30 — Qualifying 2/2");
        assert_eq!(rows[2]["value"]["mode"], "freebet");
        assert_eq!(rows[2]["value"]["title"], "Bet £10 get £30 — Free bet 1/3");
        assert_eq!(rows[2]["value"]["plan"]["free_stake_returned"], true);
        assert_eq!(rows[4]["value"]["title"], "Bet £10 get £30 — Free bet 3/3");

        let listed: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 5);
        assert_eq!(listed[0]["value"]["title"], "Bet £10 get £30 — Qualifying 1/2");
        assert_eq!(listed[4]["value"]["title"], "Bet £10 get £30 — Free bet 3/3");
    }

    #[tokio::test]
    async fn settings_configures_match_days_max_matches_and_api_limits() {
        let password = "match-days-settings-test-pw";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        let initial: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(initial["value"]["match_days"], 7);
        assert_eq!(initial["value"]["max_matches"], 40);
        assert_eq!(initial["value"]["confirm_refresh_popup"], false);

        let save = client
            .put(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "provider": "the_odds_api",
                "value": {
                    "exchange": "smarkets",
                    "commission": 2.0,
                    "stake": 10.0,
                    "share_linked_blocks": false,
                    "matched_exchange": null,
                    "match_days": 5,
                    "max_matches": 25,
                    "confirm_refresh_popup": true
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save.status(), StatusCode::NO_CONTENT);

        let limits = client
            .put(format!("{}/api/settings/api-limits", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "the_odds_api": 750, "oddspapi": 300 }))
            .send()
            .await
            .unwrap();
        assert_eq!(limits.status(), StatusCode::NO_CONTENT);

        let after: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after["value"]["match_days"], 5);
        assert_eq!(after["value"]["max_matches"], 25);
        assert_eq!(after["value"]["confirm_refresh_popup"], true);
        assert_eq!(after["api_limits"]["the_odds_api"], 750);
        assert_eq!(after["api_limits"]["oddspapi"], 300);
    }

    #[tokio::test]
    async fn external_free_bet_rest_api_enforces_toggle_bearer_auth_and_idempotency() {
        let password = "integration-test-password-123";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;
        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Paddy Power", "feed": "paddypower", "status": "known" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        // Disabled by default -> 403 Forbidden.
        let disabled = client
            .post(format!("{}/api/v1/free-bets", server.base))
            .json(&json!({ "book": "bet365", "stake": 10.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(disabled.status(), StatusCode::FORBIDDEN);

        // Enable API in Settings without a token -> 503 Service Unavailable.
        let enable = client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(enable.status(), StatusCode::OK);

        let no_token = client
            .get(format!("{}/api/v1/bookmakers", server.base))
            .send()
            .await
            .unwrap();
        assert_eq!(no_token.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Generate bearer token.
        let token_res = client
            .post(format!("{}/api/settings/external-api/token", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(token_res.status(), StatusCode::CREATED);
        let token_json: Value = token_res.json().await.unwrap();
        let token = token_json["token"].as_str().unwrap().to_owned();
        assert!(token.starts_with("dockodds_fb_"));

        // Wrong token -> 401 Unauthorized with WWW-Authenticate: Bearer.
        let bad_auth = client
            .get(format!("{}/api/v1/bookmakers", server.base))
            .header(header::AUTHORIZATION, "Bearer wrong-token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_auth.status(), StatusCode::UNAUTHORIZED);
        assert!(bad_auth.headers().get(header::WWW_AUTHENTICATE).is_some());

        // List bookmakers with valid token.
        let bookies: Value = client
            .get(format!("{}/api/v1/bookmakers", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bookies["count"].as_u64().unwrap(), 1);

        // Submit 2 free bets by display name ("Paddy Power") with idempotency key.
        let payload = json!({
            "book": "Paddy Power",
            "stake": 5.0,
            "count": 2,
            "title": "Weekend promo",
            "stake_returned": false,
            "due": "2026-12-25",
            "league": "soccer_epl",
            "min_odds": 4.0,
            "max_odds": 10.0,
            "note": "Submitted via webhook",
            "idempotency_key": "webhook-req-001"
        });
        let created_res = client
            .post(format!("{}/api/v1/free-bets", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(created_res.status(), StatusCode::CREATED);
        let created: Value = created_res.json().await.unwrap();
        assert_eq!(created["duplicate"], false);
        assert_eq!(created["count"], 2);
        assert_eq!(created["free_bets"][0]["book"], "paddypower");
        assert_eq!(created["free_bets"][0]["title"], "Weekend promo — Free bet 1/2");
        assert_eq!(created["free_bets"][1]["title"], "Weekend promo — Free bet 2/2");

        // Replay with same idempotency key -> 200 OK with duplicate: true and identical IDs.
        let replay_res = client
            .post(format!("{}/api/v1/free-bets", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(replay_res.status(), StatusCode::OK);
        let replay: Value = replay_res.json().await.unwrap();
        assert_eq!(replay["duplicate"], true);
        assert_eq!(replay["free_bets"][0]["id"], created["free_bets"][0]["id"]);

        // List pending free bets confirms exactly 2 created (no duplicates).
        let listed: Value = client
            .get(format!("{}/api/v1/free-bets", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(listed["count"], 2);

        // Disable in Settings -> immediately blocks even with valid token.
        let disable = client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(disable.status(), StatusCode::OK);
        let blocked = client
            .get(format!("{}/api/v1/free-bets", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN);

        // Re-enable and revoke token -> 503 Service Unavailable.
        client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        let revoke = client
            .delete(format!("{}/api/settings/external-api/token", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(revoke.status(), StatusCode::NO_CONTENT);
        let after_revoke = client
            .get(format!("{}/api/v1/free-bets", server.base))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(after_revoke.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn weekly_bet_clubs_queue_track_progress_and_delete() {
        let password = "integration-test-password-123";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;
        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Paddy Power", "feed": "paddypower", "status": "known" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let created_res = client
            .post(format!("{}/api/clubs", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "paddypower",
                "title": "Paddy Power Club",
                "qualifying": 2,
                "qualifying_stake": 5.0,
                "free": 1,
                "free_stake": 5.0,
                "note": "Min odds 2.0",
                "plan": {
                    "league": "soccer_epl",
                    "due": null,
                    "free_stake_returned": false,
                    "filters": { "min_back": 2.0 }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(created_res.status(), StatusCode::CREATED);
        let created: Value = created_res.json().await.unwrap();
        let club_id = created["id"].as_str().unwrap().to_owned();

        let run_first: Value = client
            .post(format!("{}/api/clubs/{club_id}/run", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(run_first["added"], 3);
        assert_eq!(run_first["already_queued"], false);

        let run_second: Value = client
            .post(format!("{}/api/clubs/{club_id}/run", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(run_second["added"], 0);
        assert_eq!(run_second["already_queued"], true);

        let tasks: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let qual_task_id = tasks
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row["value"]["club_id"].as_str() == Some(club_id.as_str())
                    && row["value"]["mode"].as_str() == Some("qualifying")
            })
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let log_res = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": "0000000000000000000000000000c10b",
                "book": "paddypower",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "task_id": qual_task_id,
                "prices": {
                    "back": 2.5,
                    "lay": 2.55,
                    "stake": 5.0,
                    "commission": 2.0,
                    "mode": "qualifying",
                    "stake_returned": false
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(log_res.status(), StatusCode::OK);

        let report: Value = client
            .get(format!("{}/api/clubs", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let club_entry = report["clubs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"].as_str() == Some(club_id.as_str()))
            .unwrap();
        assert_eq!(club_entry["queued_this_week"], true);
        assert_eq!(club_entry["open_qualifying"], 1);
        assert_eq!(club_entry["open_free"], 1);
        assert_eq!(club_entry["done_qualifying"], 1);
        assert_eq!(club_entry["done_free"], 0);

        let del_res = client
            .delete(format!("{}/api/clubs/{club_id}", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(del_res.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn first_run_setup_sets_username_password_currency_and_locks_setup() {
        let dir = std::env::temp_dir().join(format!("dockodds-setup-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let secrets = Secrets::open(&dir).unwrap();
        let auth = Auth::new(&secrets, &dir.join("local-settings"), false, false).unwrap();
        assert!(auth.needs_setup());

        let app = Arc::new(App {
            store,
            secrets,
            auth,
            external_api: external_api::ExternalApi::default(),
            gmail: gmail::Gmail::new(),
            refresh: odds::refresh::Refresh::new().unwrap(),
            maintenance: maintenance::Maintenance::from_env().unwrap(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, routes(app)).await;
        });

        let client = reqwest::Client::new();
        let status: Value = client
            .get(format!("{base}/api/setup/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["setup_required"], true);
        assert_eq!(status["username_required"], false);

        let unauth = client
            .get(format!("{base}/api/settings"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let setup_res = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "alex",
                "password": "first-run-setup-password-123",
                "currency": "EUR",
                "exchange": "betfair_ex_uk",
                "commission": 5.0,
                "provider": "the_odds_api",
                "api_key": "synthetic-setup-key",
                "auto_log_profit": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(setup_res.status(), StatusCode::NO_CONTENT);
        let cookie = setup_res
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();

        let status_after: Value = client
            .get(format!("{base}/api/setup/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_after["setup_required"], false);
        assert_eq!(status_after["username_required"], true);

        let replay = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "attacker",
                "password": "attacker-password-123456"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);

        let settings: Value = client
            .get(format!("{base}/api/settings"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings["value"]["currency"], "EUR");
        assert_eq!(settings["value"]["exchange"], "betfair_ex_uk");
        assert_eq!(settings["keys"]["the_odds_api"], true);

        let wrong_user = client
            .post(format!("{base}/api/login"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "wrong",
                "password": "first-run-setup-password-123"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_user.status(), StatusCode::UNAUTHORIZED);

        let good_login = client
            .post(format!("{base}/api/login"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "ALEX",
                "password": "first-run-setup-password-123"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(good_login.status(), StatusCode::NO_CONTENT);

        handle.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn first_run_setup_allows_no_password_open_workspace() {
        let dir = std::env::temp_dir().join(format!("dockodds-open-setup-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let secrets = Secrets::open(&dir).unwrap();
        let auth = Auth::new(&secrets, &dir.join("local-settings"), false, false).unwrap();
        assert!(auth.needs_setup());

        let app = Arc::new(App {
            store,
            secrets,
            auth,
            external_api: external_api::ExternalApi::default(),
            gmail: gmail::Gmail::new(),
            refresh: odds::refresh::Refresh::new().unwrap(),
            maintenance: maintenance::Maintenance::from_env().unwrap(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, routes(app)).await;
        });

        let client = reqwest::Client::new();
        let setup_res = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "",
                "password": "",
                "currency": "USD",
                "exchange": "smarkets",
                "commission": 2.0,
                "provider": "manual",
                "auto_log_profit": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(setup_res.status(), StatusCode::NO_CONTENT);

        let status: Value = client
            .get(format!("{base}/api/setup/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["setup_required"], false);

        // Setup is permanently locked after completion.
        let replay = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({ "password": "late" }))
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);

        // Workspace is accessible without a cookie, with CSRF guard still enforced.
        let session: Value = client
            .get(format!("{base}/api/session"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(session["open"], true);

        let settings: Value = client
            .get(format!("{base}/api/settings"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings["value"]["currency"], "USD");

        let no_csrf = client
            .post(format!("{base}/api/books"))
            .json(&json!({ "name": "Test", "feed": "", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

        handle.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn railway_setup_requires_username_and_strong_password() {
        let dir = std::env::temp_dir().join(format!("dockodds-cloud-setup-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let secrets = Secrets::open(&dir).unwrap();
        let auth =
            Auth::new_with_policy(&secrets, &dir.join("local-settings"), true, false, true)
                .unwrap();
        assert!(auth.needs_setup());

        let app = Arc::new(App {
            store,
            secrets,
            auth,
            external_api: external_api::ExternalApi::default(),
            gmail: gmail::Gmail::new(),
            refresh: odds::refresh::Refresh::new().unwrap(),
            maintenance: maintenance::Maintenance::from_env().unwrap(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, routes(app)).await;
        });

        let client = reqwest::Client::new();
        let status: Value = client
            .get(format!("{base}/api/setup/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["setup_required"], true);
        assert_eq!(status["credentials_required"], true);

        // Missing username/password or weak password rejected with 400.
        for payload in [
            json!({ "username": "", "password": "" }),
            json!({ "username": "alex", "password": "" }),
            json!({ "username": "alex", "password": "password123" }),
            json!({ "username": "alex", "password": "Alex-Strong-99!" }),
        ] {
            let res = client
                .post(format!("{base}/api/setup"))
                .header("x-matched-better", "web")
                .json(&payload)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        }

        // Strong password + username succeeds and locks setup.
        let ok_res = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({
                "username": "alex",
                "password": "DockOdds-Cloud-2026!",
                "currency": "GBP",
                "exchange": "smarkets",
                "commission": 2.0,
                "provider": "the_odds_api"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_res.status(), StatusCode::NO_CONTENT);

        let replay = client
            .post(format!("{base}/api/setup"))
            .header("x-matched-better", "web")
            .json(&json!({ "username": "other", "password": "Other-Strong-2026!" }))
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);

        handle.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn gmail_imap_test_scan_and_add_todo_flow() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let moved_uids = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let moved_uids_server = moved_uids.clone();
        let search_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let search_count_server = search_count.clone();
        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = mock_listener.local_addr().unwrap().port();
        let mock_handle = tokio::spawn(async move {
            while let Ok((stream, _)) = mock_listener.accept().await {
                let moved_uids = moved_uids_server.clone();
                let search_count = search_count_server.clone();
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    let _ = writer.write_all(b"* OK Mock IMAP4rev1 Ready\r\n").await;
                    while let Ok(Some(line)) = lines.next_line().await {
                        let mut parts = line.splitn(2, ' ');
                        let tag = parts.next().unwrap_or("A000");
                        let cmd = parts.next().unwrap_or("");
                        if cmd.starts_with("LOGIN ") {
                            assert!(cmd.contains("\"bettor@example.com\""));
                            assert!(cmd.contains("\"mock-app-password\""));
                            let _ = writer
                                .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("EXAMINE ") {
                            let _ = writer
                                .write_all(format!("* 3 EXISTS\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("SELECT ") {
                            let _ = writer
                                .write_all(format!("* 3 EXISTS\r\n{tag} OK [READ-WRITE] SELECT completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("LIST ") {
                            let _ = writer
                                .write_all(
                                    format!(
                                        "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n* LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Bin\"\r\n{tag} OK LIST completed\r\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if let Some(rest) = cmd.strip_prefix("UID MOVE ") {
                            assert!(rest.contains("\"[Gmail]/Bin\""));
                            if let Some(uid) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                                moved_uids.lock().unwrap().push(uid);
                            }
                            let _ = writer
                                .write_all(format!("{tag} OK MOVE completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("UID SEARCH ") {
                            let pass = search_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let uids = if pass == 0 { "101 102 103" } else { "104" };
                            let _ = writer
                                .write_all(format!("* SEARCH {uids}\r\n{tag} OK SEARCH completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("UID FETCH 101 ") {
                            let hdr = b"From: Coral Offers <offers@coral.co.uk>\r\nSubject: =?UTF-8?Q?Weekend_=C2=A35_Free_Bet_Reload_Offer?=\r\n";
                            let body = b"Exclusive Coral reload offer! Bet \xc2\xa310 on football at min odds 1.5 and get a \xc2\xa35 Free Bet.";
                            let resp = format!(
                                "* 1 FETCH (UID 101 INTERNALDATE \"17-Dec-2026 14:30:00 +0000\" BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n",
                                hdr.len()
                            );
                            let _ = writer.write_all(resp.as_bytes()).await;
                            let _ = writer.write_all(hdr).await;
                            let resp2 = format!(" BODY[TEXT]<0> {{{}}}\r\n", body.len());
                            let _ = writer.write_all(resp2.as_bytes()).await;
                            let _ = writer.write_all(body).await;
                            let _ = writer
                                .write_all(format!(")\r\n{tag} OK FETCH completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("UID FETCH 102 ") {
                            let hdr = b"From: Grocer <receipts@shop.test>\r\nSubject: Weekly receipt\r\n";
                            let body = b"Your supermarket receipt is ready to view online.";
                            let resp = format!(
                                "* 2 FETCH (UID 102 INTERNALDATE \"17-Dec-2026 12:00:00 +0000\" BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n",
                                hdr.len()
                            );
                            let _ = writer.write_all(resp.as_bytes()).await;
                            let _ = writer.write_all(hdr).await;
                            let resp2 = format!(" BODY[TEXT]<0> {{{}}}\r\n", body.len());
                            let _ = writer.write_all(resp2.as_bytes()).await;
                            let _ = writer.write_all(body).await;
                            let _ = writer
                                .write_all(format!(")\r\n{tag} OK FETCH completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("UID FETCH 103 ") {
                            let hdr = b"From: Coral Offers <offers@coral.co.uk>\r\nSubject: Bet Builder Free Bet\r\n";
                            let body = b"Place a \xc2\xa310 Bet Builder on Sunday football and get a \xc2\xa35 Free Bet.";
                            let resp = format!(
                                "* 3 FETCH (UID 103 INTERNALDATE \"17-Dec-2026 13:00:00 +0000\" BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n",
                                hdr.len()
                            );
                            let _ = writer.write_all(resp.as_bytes()).await;
                            let _ = writer.write_all(hdr).await;
                            let resp2 = format!(" BODY[TEXT]<0> {{{}}}\r\n", body.len());
                            let _ = writer.write_all(resp2.as_bytes()).await;
                            let _ = writer.write_all(body).await;
                            let _ = writer
                                .write_all(format!(")\r\n{tag} OK FETCH completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("UID FETCH 104 ") {
                            let hdr = b"From: Coral Offers <offers@coral.co.uk>\r\nSubject: Football Acca Reload\r\n";
                            let body = b"Place \xc2\xa310 on a 4-fold football acca at min odds 1.2 per leg and combined odds 3.0 to get a \xc2\xa35 Free Bet.";
                            let resp = format!(
                                "* 4 FETCH (UID 104 INTERNALDATE \"17-Dec-2026 15:00:00 +0000\" BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n",
                                hdr.len()
                            );
                            let _ = writer.write_all(resp.as_bytes()).await;
                            let _ = writer.write_all(hdr).await;
                            let resp2 = format!(" BODY[TEXT]<0> {{{}}}\r\n", body.len());
                            let _ = writer.write_all(resp2.as_bytes()).await;
                            let _ = writer.write_all(body).await;
                            let _ = writer
                                .write_all(format!(")\r\n{tag} OK FETCH completed\r\n").as_bytes())
                                .await;
                        } else if cmd.starts_with("LOGOUT") {
                            let _ = writer
                                .write_all(format!("* BYE\r\n{tag} OK LOGOUT completed\r\n").as_bytes())
                                .await;
                            break;
                        } else {
                            let _ = writer
                                .write_all(format!("{tag} BAD unknown\r\n").as_bytes())
                                .await;
                        }
                    }
                });
            }
        });

        let dir = std::env::temp_dir().join(format!("dockodds-imap-test-{}", store::id()));
        let password = format!("pw-{}", store::id());
        let store = Store::new(&dir).unwrap();
        let secrets = Secrets::open(&dir).unwrap();
        secrets
            .save("app-password", Some(&hash_password(&password).unwrap()))
            .unwrap();
        let auth = Auth::new(&secrets, &dir.join("local-settings"), false, false).unwrap();
        let app = Arc::new(App {
            store,
            secrets,
            auth,
            external_api: external_api::ExternalApi::default(),
            gmail: gmail::Gmail::plaintext_for_tests(),
            refresh: odds::refresh::Refresh::new().unwrap(),
            maintenance: maintenance::Maintenance::from_env().unwrap(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, routes(app)).await;
        });

        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &base, &password).await;

        let add_book = client
            .post(format!("{base}/api/books"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        let save_imap = client
            .put(format!("{base}/api/gmail/imap"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "email": "bettor@example.com",
                "password": "mock-app-password",
                "host": "127.0.0.1",
                "port": mock_port,
                "mailbox": "INBOX"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_imap.status(), StatusCode::NO_CONTENT);

        let status: Value = client
            .get(format!("{base}/api/gmail"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["configured"], true);
        assert_eq!(status["has_password"], true);
        assert_eq!(status["email"], "bettor@example.com");
        assert_eq!(status["host"], "127.0.0.1");
        assert_eq!(status["port"], mock_port);
        assert!(!status.to_string().contains("mock-app-password"));

        let tested: Value = client
            .post(format!("{base}/api/gmail/test"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tested["ok"], true);

        let scanned: Value = client
            .post(format!("{base}/api/gmail/scan"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(scanned["scanned"], 3);
        assert_eq!(scanned["matched"], 1);
        assert_eq!(scanned["new_offers"], 1);
        assert_eq!(scanned["skipped_bet_builder"], 1);
        let offer = &scanned["offers"][0];
        assert_eq!(offer["message_id"], "imap-101");
        assert_eq!(offer["subject"], "Weekend £5 Free Bet Reload Offer");
        assert_eq!(offer["detected_book"], "coral");
        assert_eq!(offer["qualifying_stake"], 10.0);
        assert_eq!(offer["free_stake"], 5.0);
        assert_eq!(offer["min_odds"], 1.5);

        let add_todo = client
            .post(format!("{base}/api/gmail/offers/imap-101/add-todo"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "delete_email": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_todo.status(), StatusCode::CREATED);
        let add_body: Value = add_todo.json().await.unwrap();
        assert_eq!(add_body["added"], 2);
        assert_eq!(add_body["email_deleted"], true);
        assert_eq!(add_body["deleted_destination"], "[Gmail]/Bin");
        assert_eq!(*moved_uids.lock().unwrap(), vec![101]);

        // Enable auto-ingest + delete-after-add and scan an incoming 4-fold Football Acca reload.
        let save_cfg = client
            .put(format!("{base}/api/gmail/config"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "keywords": ["free bet", "reload", "acca"],
                "lookback_days": 7,
                "max_messages": 50,
                "filters": {
                    "allow_singles": true,
                    "allow_accas": true,
                    "exclude_bet_builders": true,
                    "exclude_non_sports": true
                },
                "auto_add_todos": true,
                "delete_after_add": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_cfg.status(), StatusCode::OK);

        let auto_scan: Value = client
            .post(format!("{base}/api/gmail/scan"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(auto_scan["auto_added_offers"], 1);
        assert_eq!(auto_scan["auto_added_tasks"], 2);
        assert_eq!(auto_scan["deleted_emails"], 1);
        assert_eq!(*moved_uids.lock().unwrap(), vec![101, 104]);

        let tasks: Value = client
            .get(format!("{base}/api/tasks"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let rows = tasks.as_array().unwrap();
        assert_eq!(rows.len(), 4);
        let acca_qual = rows
            .iter()
            .find(|r| r["value"]["format"] == "accumulator")
            .expect("expected auto-ingested accumulator qualifying task");
        assert_eq!(acca_qual["value"]["mode"], "qualifying");
        assert_eq!(acca_qual["value"]["stake"], 10.0);
        assert_eq!(acca_qual["value"]["acca"]["legs"], 4);
        assert_eq!(acca_qual["value"]["acca"]["min_leg"], 1.2);
        assert_eq!(acca_qual["value"]["acca"]["min_combined"], 3.0);
        assert_eq!(acca_qual["value"]["mixed_formats"], true);

        let direct_delete: Value = client
            .post(format!("{base}/api/gmail/offers/imap-102/delete-email"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(direct_delete["deleted"], true);
        assert_eq!(direct_delete["destination"], "[Gmail]/Bin");
        assert_eq!(*moved_uids.lock().unwrap(), vec![101, 104, 102]);

        let remove = client
            .delete(format!("{base}/api/gmail/imap"))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::NO_CONTENT);

        let cleared: Value = client
            .get(format!("{base}/api/gmail"))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(cleared["configured"], false);
        assert_eq!(cleared["has_password"], false);
        assert!(cleared["email"].is_null());

        handle.abort();
        mock_handle.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn email_scanner_is_opt_in_and_fail_closed_when_disabled() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        // Fresh workspace starts with email scanner disabled.
        let settings: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings["email_scanner"]["enabled"], false);

        let gmail_status: Value = client
            .get(format!("{}/api/gmail", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(gmail_status["enabled"], false);

        // Scanning while disabled fails closed with 403 Forbidden.
        let scan_blocked = client
            .post(format!("{}/api/gmail/scan", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(scan_blocked.status(), StatusCode::FORBIDDEN);

        // Opting in enables the Email page; opting back out hides and blocks it again.
        let enable_res = client
            .put(format!("{}/api/gmail/enabled", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(enable_res.status(), StatusCode::OK);

        let settings_on: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings_on["email_scanner"]["enabled"], true);

        let disable_res = client
            .put(format!("{}/api/gmail/enabled", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(disable_res.status(), StatusCode::OK);

        let settings_off: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings_off["email_scanner"]["enabled"], false);
    }

    #[tokio::test]
    async fn agent_v1_api_todos_balances_and_bets_flow() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        // Enable external API and generate token.
        let enable = client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(enable.status(), StatusCode::OK);

        let token_res: Value = client
            .post(format!("{}/api/settings/external-api/token", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let bearer = format!("Bearer {}", token_res["token"].as_str().unwrap());

        // Agent logs bookie account balance.
        let set_bal: Value = client
            .put(format!("{}/api/v1/bookmakers/coral/balance", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "balance": 64.50,
                "free_bet_balance": 10.0,
                "note": "Checked after kickoff"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(set_bal["balance"], 64.5);
        assert_eq!(set_bal["balance_pence"], 6450);
        assert_eq!(set_bal["free_bet_balance"], 10.0);

        let all_bal: Value = client
            .get(format!("{}/api/v1/balances", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(all_bal["count"], 1);
        assert_eq!(all_bal["total_balance"], 64.5);
        assert_eq!(all_bal["total_free_bet_balance"], 10.0);

        // Agent creates a qualifying to-do and a free-bet to-do, lists & inspects them.
        let created_qual: Value = client
            .post(format!("{}/api/v1/todos", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .header("Idempotency-Key", "agent-qual-1")
            .json(&json!({
                "book": "coral",
                "mode": "qualifying",
                "title": "Coral Weekend Qualifier",
                "stake": 10.0,
                "min_odds": 1.5
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(created_qual["count"], 1);
        let qual_id = created_qual["todos"][0]["id"].as_str().unwrap().to_owned();

        let created_free: Value = client
            .post(format!("{}/api/v1/todos", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "mode": "freebet",
                "title": "Coral £5 Free Bet",
                "stake": 5.0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let free_id = created_free["todos"][0]["id"].as_str().unwrap().to_owned();

        let listed_todos: Value = client
            .get(format!("{}/api/v1/todos?book=coral", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(listed_todos["count"], 2);

        // Agent logs a bet against the qualifying to-do, completing it atomically.
        let logged_bet: Value = client
            .post(format!("{}/api/v1/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .header("Idempotency-Key", "agent-bet-1")
            .json(&json!({
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "mode": "qualifying",
                "stake": 10.0,
                "back": 2.0,
                "lay": 2.04,
                "task_id": qual_id
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(logged_bet["already_logged"], false);
        assert_eq!(logged_bet["task_completed"], true);

        // Idempotent retry succeeds without duplicating.
        let retry_bet: Value = client
            .post(format!("{}/api/v1/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .header("Idempotency-Key", "agent-bet-1")
            .json(&json!({
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "mode": "qualifying",
                "stake": 10.0,
                "back": 2.0,
                "lay": 2.04,
                "task_id": qual_id
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(retry_bet["already_logged"], true);

        // Qualifying to-do was completed; delete the remaining free-bet to-do via API.
        let remaining: Value = client
            .get(format!("{}/api/v1/todos", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(remaining["count"], 1);
        assert_eq!(remaining["todos"][0]["id"], free_id);

        let del_todo = client
            .delete(format!("{}/api/v1/todos/{free_id}", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap();
        assert_eq!(del_todo.status(), StatusCode::NO_CONTENT);

        let bets_list: Value = client
            .get(format!("{}/api/v1/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bets_list["count"], 1);
        assert_eq!(bets_list["bets"][0]["value"]["event"], "Arsenal v Chelsea");

        // Linked offer bundle: create 1 qualifying + 1 free bet, log both, and verify net profit per offer.
        let offer_res: Value = client
            .post(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "title": "Coral Bet £10 Get £5",
                "qualifying_count": 1,
                "qualifying_stake": 10.0,
                "qualifying_min_odds": 1.5,
                "free_count": 1,
                "free_stake": 5.0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let offer_group = offer_res["offer_group"].as_str().unwrap().to_owned();
        let offer_todos = offer_res["todos"].as_array().unwrap();
        assert_eq!(offer_todos.len(), 2);
        let linked_qual_id = offer_todos[0]["id"].as_str().unwrap().to_owned();
        let linked_free_id = offer_todos[1]["id"].as_str().unwrap().to_owned();
        assert_eq!(offer_todos[0]["offer_group"], offer_group);
        assert_eq!(offer_todos[1]["offer_group"], offer_group);

        let log_q: Value = client
            .post(format!("{}/api/v1/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "event": "Liverpool v Spurs",
                "selection": "Liverpool",
                "mode": "qualifying",
                "stake": 10.0,
                "back": 2.0,
                "lay": 2.04,
                "task_id": linked_qual_id
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let q_pence = log_q["expected_pence"].as_i64().unwrap();

        // While free bet is still pending, offer status is in_progress with pending_todos = 1.
        let mid_offers: Value = client
            .get(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(mid_offers["count"], 1);
        assert_eq!(mid_offers["offers"][0]["status"], "in_progress");
        assert_eq!(mid_offers["offers"][0]["pending_todos"], 1);
        assert_eq!(mid_offers["offers"][0]["qualifying_pence"], q_pence);

        let log_f: Value = client
            .post(format!("{}/api/v1/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "event": "Everton v Villa",
                "selection": "Draw",
                "mode": "freebet",
                "stake": 5.0,
                "back": 5.0,
                "lay": 5.2,
                "task_id": linked_free_id
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let f_pence = log_f["expected_pence"].as_i64().unwrap();

        let done_offers: Value = client
            .get(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(done_offers["offers"][0]["pending_todos"], 0);
        assert_eq!(done_offers["offers"][0]["qualifying_pence"], q_pence);
        assert_eq!(done_offers["offers"][0]["freebet_pence"], f_pence);
        assert_eq!(done_offers["offers"][0]["net_pence"], q_pence + f_pence);
        assert!(done_offers["offers"][0]["net_pence"].as_i64().unwrap() > 0);
    }

    #[tokio::test]
    async fn auto_log_lesser_settles_existing_open_bets_automatically() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        // Log a qualifying bet while auto_log_profit is OFF -> stays open.
        let log_res = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": "0123456789abcdef0123456789abcdef",
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "prices": {
                    "back": 2.0,
                    "lay": 2.04,
                    "stake": 10.0,
                    "commission": 2.0,
                    "mode": "qualifying",
                    "stake_returned": false
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(log_res.status(), StatusCode::OK);

        let before: Value = client
            .get(format!("{}/api/ledger", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(before["open"].as_array().unwrap().len(), 1);
        assert_eq!(before["recent_settled"].as_array().unwrap().len(), 0);
        let expected_lowest = before["open"][0]["value"]["expected_pence"].as_i64().unwrap();

        // Enable auto_log_profit with profit_strategy = "lesser" (take the lowest).
        let save_maint = client
            .put(format!("{}/api/maintenance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "bet_retention_days": 180,
                "auto_log_profit": true,
                "profit_strategy": "lesser"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_maint.status(), StatusCode::NO_CONTENT);

        // Bet log must now have 0 open bets and 1 auto-settled bet at the lowest outcome.
        let after: Value = client
            .get(format!("{}/api/ledger", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after["open"].as_array().unwrap().len(), 0);
        assert_eq!(after["recent_settled"].as_array().unwrap().len(), 1);
        assert_eq!(after["realised_pence"].as_i64().unwrap(), expected_lowest);
    }

    #[tokio::test]
    async fn ev_validation_uses_historical_rates_and_removes_negative_ev_todos() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        // Enable external API and generate a Bearer token.
        let enable = client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(enable.status(), StatusCode::OK);
        let token_res: Value = client
            .post(format!("{}/api/settings/external-api/token", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let bearer = format!("Bearer {}", token_res["token"].as_str().unwrap());

        // Seed 3 historical qualifying singles (-10% average loss: stake £10, back 2.0, lay 2.22 @ 2% comm ~ -£1.00)
        // and 3 historical free bets (~65% extraction: stake £10, back 4.0, lay 4.55 @ 2% comm).
        for idx in 0..3 {
            let _ = client
                .post(format!("{}/api/v1/bets", server.base))
                .header(header::AUTHORIZATION, &bearer)
                .json(&json!({
                    "book": "coral",
                    "event": format!("Historical Quali {idx}"),
                    "selection": "Home",
                    "mode": "qualifying",
                    "stake": 10.0,
                    "back": 2.0,
                    "lay": 2.22
                }))
                .send()
                .await
                .unwrap();
            let _ = client
                .post(format!("{}/api/v1/bets", server.base))
                .header(header::AUTHORIZATION, &bearer)
                .json(&json!({
                    "book": "coral",
                    "event": format!("Historical Free {idx}"),
                    "selection": "Away",
                    "mode": "freebet",
                    "stake": 10.0,
                    "back": 4.0,
                    "lay": 4.55
                }))
                .send()
                .await
                .unwrap();
        }

        // Verify empirical rates are loaded from history (sample_size == 3, from_history == true).
        let ev_info: Value = client
            .get(format!("{}/api/v1/ev", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ev_info["rates"]["qualifying_single"]["from_history"], true);
        assert_eq!(ev_info["rates"]["qualifying_single"]["sample_size"], 3);
        assert_eq!(ev_info["rates"]["freebet_single_snr"]["from_history"], true);
        assert_eq!(ev_info["rates"]["freebet_single_snr"]["sample_size"], 3);

        // Offer: Bet £50 single (~ -£5.00 loss at -10%) to get £5 free bet (~ +£3.25 at +65%) -> negative EV (~ -£1.75).
        // POST /api/v1/offers should skip adding to-dos automatically.
        let skipped: Value = client
            .post(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "title": "Bad EV Reload",
                "qualifying_count": 1,
                "qualifying_stake": 50.0,
                "free_count": 1,
                "free_stake": 5.0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(skipped["skipped_negative_ev"], true);
        assert_eq!(skipped["count"], 0);
        assert!(skipped["ev"]["true_ev_pence"].as_i64().unwrap() < 0);

        // Now force-create that negative-EV offer (e.g. legacy or override) alongside a profitable one.
        let forced_bad = client
            .post(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "title": "Forced Bad Reload",
                "qualifying_count": 1,
                "qualifying_stake": 50.0,
                "free_count": 1,
                "free_stake": 5.0,
                "allow_negative_ev": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(forced_bad.status(), StatusCode::CREATED);

        let good_offer = client
            .post(format!("{}/api/v1/offers", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "book": "coral",
                "title": "Good EV Reload",
                "qualifying_count": 1,
                "qualifying_stake": 10.0,
                "free_count": 1,
                "free_stake": 5.0
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(good_offer.status(), StatusCode::CREATED);

        // Validate & prune pending to-dos: removes the negative-EV offer (2 tasks) and keeps the positive-EV offer (2 tasks).
        let prune: Value = client
            .post(format!("{}/api/v1/todos/validate-ev", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(prune["removed_offers"], 1);
        assert_eq!(prune["removed_tasks"], 2);

        let remaining: Value = client
            .get(format!("{}/api/v1/todos", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(remaining["count"], 2);
        assert!(
            remaining["todos"][0]["title"]
                .as_str()
                .unwrap()
                .contains("Good EV Reload")
        );
    }

    #[tokio::test]
    async fn calculators_and_money_back_finders_work_over_http() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let script = client
            .get(format!("{}/calculators.js", server.base))
            .send()
            .await
            .unwrap();
        assert_eq!(script.status(), StatusCode::OK);

        // Exercise POST /api/calculators across key modes.
        let mb: Value = client
            .post(format!("{}/api/calculators", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "calculator": "money_back",
                "back": 5.0,
                "lay": 5.1,
                "stake": 10.0,
                "commission": 2.0,
                "refund_amount": 10.0,
                "retention_pct": 75.0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(mb["calculator"], "money_back");
        assert_eq!(mb["lay_stake"], 8.37);
        assert!(mb["expected_pence"].as_i64().unwrap() > 550);

        let ep: Value = client
            .post(format!("{}/api/calculators", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "calculator": "early_payout",
                "back": 3.0,
                "lay": 3.05,
                "stake": 20.0,
                "commission": 2.0,
                "cashout_back_odds": 1.2
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ep["calculator"], "early_payout");
        assert!(ep["guaranteed_locked_profit"].as_f64().unwrap() > 8.0);

        let bad = client
            .post(format!("{}/api/calculators", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "calculator": "money_back",
                "back": 0.9,
                "lay": 2.0,
                "stake": 10.0,
                "commission": 2.0,
                "refund_amount": 10.0,
                "retention_pct": 75.0
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // Add Coral bookmaker and seed 3 saved fixtures into SQLite cache.
        let _ = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();

        let now = Utc::now();
        let make_event = |id: &str, hours: i64, back: f64, lay: f64| {
            json!({
                "id": id,
                "home_team": format!("Home {id}"),
                "away_team": format!("Away {id}"),
                "commence_time": (now + chrono::Duration::hours(hours)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "coral",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [{ "name": "Home", "price": back, "last_update": now.to_rfc3339() }]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h_lay",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [{ "name": "Home", "price": lay, "bet_limit": 100.0, "last_update": now.to_rfc3339() }]
                        }]
                    }
                ]
            })
        };
        let snapshot: odds::cache::Snapshot = serde_json::from_value(json!({
            "fetched_at": now.to_rfc3339(),
            "events": [
                make_event("e1", 3, 1.5, 1.52),
                make_event("e2", 6, 1.6, 1.62),
                make_event("e3", 9, 5.0, 5.1)
            ]
        }))
        .unwrap();
        {
            let db = server.store.open().unwrap();
            crate::store::put(&db, "odds", "soccer_epl/coral/smarkets", &snapshot).unwrap();
        }

        // Singles Money Back Finder ranks the 5.0/5.1 match first.
        let singles: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "league": "soccer_epl",
                "mode": "qualifying",
                "stake": 10.0,
                "money_back": { "refund_amount": 10.0, "retention_pct": 75.0 }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let rows = singles["matches"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["fixture"]["id"], "e3");
        assert!(rows[0]["money_back"]["expected_pence"].as_i64().unwrap() > 550);

        // Accas Money Back (Acca Insurance) Finder computes lock-in profit and per-leg plan.
        let accas: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "league": "soccer_epl",
                "stake": 10.0,
                "legs": 3,
                "min_leg": 1.0,
                "min_combined": 1.0,
                "verified_only": true,
                "money_back": {
                    "refund_amount": 10.0,
                    "retention_pct": 75.0,
                    "sequential_only": true
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let acca_rows = accas["accas"].as_array().unwrap();
        assert_eq!(acca_rows.len(), 1);
        assert_eq!(acca_rows[0]["money_back"]["sequential_ok"], true);
        assert_eq!(
            acca_rows[0]["money_back"]["legs_plan"].as_array().unwrap().len(),
            3
        );
    }

    #[tokio::test]
    async fn daily_offers_config_cards_done_and_v1_api_flow() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let _ = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        let _ = client
            .put(format!("{}/api/settings/external-api", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        let token_res: Value = client
            .post(format!("{}/api/settings/external-api/token", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let bearer = format!("Bearer {}", token_res["token"].as_str().unwrap());

        // Initially 0 daily offers configured -> Daily Offers tab stays hidden.
        let initial_settings: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(initial_settings["daily_offers"]["configured_count"], 0);

        // Configure a daily spinner via /api/v1/bookmakers/{id}/daily-offer (accepts name or ID).
        let put_res = client
            .put(format!("{}/api/v1/bookmakers/Coral/daily-offer", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "enabled": true,
                "title": "Rewards Grabber",
                "kind": "spinner",
                "url": "https://promo.coral.co.uk/en/promo/p/rewards-grabber",
                "notes": "Free daily claw machine"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(put_res.status(), StatusCode::OK);

        let board: Value = client
            .get(format!("{}/api/v1/daily-offers?pending_only=true", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board["total"], 1);
        assert_eq!(board["remaining_today"], 1);
        assert_eq!(board["items"][0]["book"], "coral");
        assert_eq!(board["items"][0]["offer"]["title"], "Rewards Grabber");

        // Mark done, then undo, then add a won £5 free bet + £10 qualifier atomically.
        let done_res = client
            .post(format!("{}/api/v1/daily-offers/coral/done", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({ "outcome": "done", "note": "No prize today" }))
            .send()
            .await
            .unwrap();
        assert_eq!(done_res.status(), StatusCode::OK);

        let pending_after_done: Value = client
            .get(format!("{}/api/v1/daily-offers?pending_only=true", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(pending_after_done["remaining_today"], 0);
        assert_eq!(pending_after_done["items"].as_array().unwrap().len(), 0);

        let undo_res = client
            .delete(format!("{}/api/v1/daily-offers/coral/done", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap();
        assert_eq!(undo_res.status(), StatusCode::NO_CONTENT);

        let bets_res: Value = client
            .post(format!("{}/api/v1/daily-offers/coral/bets", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .json(&json!({
                "qualifying_count": 1,
                "qualifying_stake": 10.0,
                "free_count": 1,
                "free_stake": 5.0,
                "note": "Daily bet & get"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bets_res["added"], 2);
        assert_eq!(bets_res["completion"]["outcome"], "added_offer");

        let todos: Value = client
            .get(format!("{}/api/v1/todos", server.base))
            .header(header::AUTHORIZATION, &bearer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(todos["count"], 2);
        assert_eq!(todos["todos"][0]["offer_group"], bets_res["offer_group"]);
        assert_eq!(todos["todos"][1]["offer_group"], bets_res["offer_group"]);
    }

    #[tokio::test]
    async fn deposits_and_smarkets_exchange_balances_update_atomically() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let add_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Sky Bet", "feed": "skybet", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_book.status(), StatusCode::CREATED);

        // Set initial Smarkets exchange balance.
        let sm_bal: Value = client
            .put(format!("{}/api/exchanges/smarkets/balance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "balance": 100.0, "note": "Starting float" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sm_bal["balance_pence"], 10_000);

        // Record £50 deposit into Smarkets (balance -> £150).
        let sm_dep: Value = client
            .post(format!("{}/api/deposits", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "venue_kind": "exchange",
                "venue_id": "smarkets",
                "direction": "deposit",
                "amount": 50.0,
                "note": "Weekend top-up"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sm_dep["balance_after_pence"], 15_000);
        let sm_dep_id = sm_dep["id"].as_str().unwrap().to_owned();

        // Record £20 deposit into Sky Bet (balance -> £20).
        let sky_dep: Value = client
            .post(format!("{}/api/deposits", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "venue_kind": "bookmaker",
                "venue_id": "skybet",
                "direction": "deposit",
                "amount": 20.0,
                "note": "Darts promo"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sky_dep["balance_after_pence"], 2_000);

        // Check rollup report.
        let report: Value = client
            .get(format!("{}/api/deposits", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(report["total_deposited_pence"], 7_000);
        assert_eq!(report["total_exchange_balance_pence"], 15_000);
        assert_eq!(report["total_bookmaker_balance_pence"], 2_000);
        assert_eq!(report["total_balance_pence"], 17_000);
        assert_eq!(report["recent"].as_array().unwrap().len(), 2);
        let sm_summary = report["exchanges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == "smarkets")
            .unwrap();
        assert_eq!(
            sm_summary["deposit_url"],
            "https://smarkets.com/account/deposit"
        );

        // Deleting the Smarkets deposit reverses the balance back to £100.
        let del = client
            .delete(format!("{}/api/deposits/{sm_dep_id}", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(del.status(), StatusCode::NO_CONTENT);

        let after: Value = client
            .get(format!("{}/api/deposits", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after["total_exchange_balance_pence"], 10_000);
        assert_eq!(after["total_deposited_pence"], 2_000);
    }

    #[tokio::test]
    async fn updates_todo_stake_and_recalculates_ev_and_bet_logging() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let book_res = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(book_res.status(), StatusCode::CREATED);

        // Add a standalone free bet to-do with the wrong stake (£10 instead of £5.50).
        let create_res = client
            .post(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Coral Free Bet",
                "mode": "freebet",
                "stake": 10.0,
                "note": "Entered wrong initially"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::CREATED);
        let created: Value = create_res.json().await.unwrap();
        let task_id = created["id"].as_str().unwrap().to_owned();
        assert_eq!(created["value"]["stake"], 10.0);

        // Initial True EV at default 75% SNR on £10 = +£7.50 (750p).
        let ev_before: Value = client
            .get(format!("{}/api/tasks/ev", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let offer_before = ev_before["offers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| {
                o["task_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == &task_id)
            })
            .unwrap();
        assert_eq!(offer_before["ev"]["true_ev_pence"], 750);

        // Reject invalid stake amounts (zero, negative, sub-penny, > £10,000).
        for bad_stake in [0.0, -5.0, 0.001, 10_001.0] {
            let bad = client
                .put(format!("{}/api/tasks/{task_id}/stake", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "stake": bad_stake }))
                .send()
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        }

        // Clearing the stake with null is allowed.
        let cleared: Value = client
            .put(format!("{}/api/tasks/{task_id}/stake", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "stake": null }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(cleared["value"]["stake"].is_null());

        // Update the free bet stake to £5.50.
        let updated: Value = client
            .put(format!("{}/api/tasks/{task_id}/stake", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "stake": 5.50 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(updated["id"], task_id);
        assert_eq!(updated["value"]["stake"], 5.5);

        // True EV recalculates immediately to 75% of £5.50 = £4.13 (413p).
        let ev_after: Value = client
            .get(format!("{}/api/tasks/ev", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let offer_after = ev_after["offers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| {
                o["task_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == &task_id)
            })
            .unwrap();
        assert_eq!(offer_after["ev"]["true_ev_pence"], 413);

        // Logging the bet with the old £10 stake is rejected, while the updated £5.50 stake succeeds.
        let wrong_bet = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": store::id(),
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "task_id": task_id,
                "prices": {
                    "back": 5.0,
                    "lay": 5.2,
                    "stake": 10.0,
                    "mode": "freebet",
                    "stake_returned": false,
                    "commission": 2.0
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_bet.status(), StatusCode::BAD_REQUEST);

        let right_bet = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": store::id(),
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "task_id": task_id,
                "prices": {
                    "back": 5.0,
                    "lay": 5.2,
                    "stake": 5.5,
                    "mode": "freebet",
                    "stake_returned": false,
                    "commission": 2.0
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(right_bet.status(), StatusCode::OK);

        // Updating stake on a completed/missing to-do returns 404.
        let missing = client
            .put(format!("{}/api/tasks/{task_id}/stake", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "stake": 5.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn exports_and_imports_workspace_json_and_bets_csv_safely() {
        let password_a = format!("pw-{}", store::id());
        let password_b = format!("pw-{}", store::id());
        let server_a = spawn_test_server(&password_a).await;
        let server_b = spawn_test_server(&password_b).await;
        let client = reqwest::Client::new();
        let cookie_a = sign_in(&client, &server_a.base, &password_a).await;
        let cookie_b = sign_in(&client, &server_b.base, &password_b).await;

        // Seed bookie, deposit, and bet in workspace A.
        let book_res = client
            .post(format!("{}/api/books", server_a.base))
            .header(header::COOKIE, &cookie_a)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(book_res.status(), StatusCode::CREATED);

        let dep_res = client
            .post(format!("{}/api/deposits", server_a.base))
            .header(header::COOKIE, &cookie_a)
            .header("x-matched-better", "web")
            .json(&json!({
                "venue_kind": "bookmaker",
                "venue_id": "coral",
                "direction": "deposit",
                "amount": 25.0,
                "note": "Initial float"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(dep_res.status(), StatusCode::CREATED);

        let bet_res = client
            .post(format!("{}/api/bets", server_a.base))
            .header(header::COOKIE, &cookie_a)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": store::id(),
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "prices": {
                    "back": 2.0,
                    "lay": 2.04,
                    "stake": 10.0,
                    "mode": "qualifying",
                    "stake_returned": false,
                    "commission": 2.0
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bet_res.status(), StatusCode::OK);

        // Export full JSON from workspace A and ensure secrets/password never appear.
        let export_res = client
            .get(format!("{}/api/data/export", server_a.base))
            .header(header::COOKIE, &cookie_a)
            .send()
            .await
            .unwrap();
        assert_eq!(export_res.status(), StatusCode::OK);
        let disp = export_res
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(disp.contains("dockodds-export-"));
        let exported_text = export_res.text().await.unwrap();
        assert!(!exported_text.contains(&password_a));
        let mut exported_json: Value = serde_json::from_str(&exported_text).unwrap();
        assert_eq!(exported_json["format"], "dockodds.export.v1");
        assert_eq!(exported_json["data"]["books"].as_array().unwrap().len(), 1);
        assert_eq!(exported_json["data"]["bets"].as_array().unwrap().len(), 1);
        assert_eq!(
            exported_json["data"]["deposits"].as_array().unwrap().len(),
            1
        );

        // Pad with extra bets so payload exceeds the default 32 KiB body cap (~45 KiB).
        let bets_arr = exported_json["data"]["bets"].as_array_mut().unwrap();
        let template_bet = bets_arr[0].clone();
        for idx in 0..120 {
            let mut copy = template_bet.clone();
            copy["id"] = json!(format!("{idx:032x}"));
            copy["value"]["event"] = json!(format!("Match {idx} with padded fixture title"));
            bets_arr.push(copy);
        }
        let large_body = serde_json::to_string(&exported_json).unwrap();
        assert!(large_body.len() > 36 * 1024);

        // Restore into workspace B using replace mode.
        let import_res = client
            .post(format!("{}/api/data/import?mode=replace", server_b.base))
            .header(header::COOKIE, &cookie_b)
            .header("x-matched-better", "web")
            .header(header::CONTENT_TYPE, "application/json")
            .body(large_body)
            .send()
            .await
            .unwrap();
        assert_eq!(import_res.status(), StatusCode::OK);
        let import_report: Value = import_res.json().await.unwrap();
        assert_eq!(import_report["mode"], "replace");
        assert_eq!(import_report["books"], 1);
        assert_eq!(import_report["bets"], 121);
        assert_eq!(import_report["deposits"], 1);

        // Export bets CSV from workspace A, then import a custom converted CSV into workspace B.
        let csv_export = client
            .get(format!("{}/api/data/export/bets.csv", server_a.base))
            .header(header::COOKIE, &cookie_a)
            .send()
            .await
            .unwrap();
        assert_eq!(csv_export.status(), StatusCode::OK);
        let csv_text = csv_export.text().await.unwrap();
        assert!(csv_text.starts_with("id,date,bookmaker,event,selection,bet_type,"));
        assert!(csv_text.contains("Coral,Arsenal v Chelsea,Arsenal,qualifying,10.00"));

        let converted_csv = "\
date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label
20/12/2026,Sky Bet,Man Utd v Everton,Man Utd,Qualifying,£10.00,2.1,2.14,Smarkets,2%,false,-£0.38,settled,sky-dec,Sky Bet Club
21/12/2026,Sky Bet,Chelsea v Fulham,Chelsea,Free Bet (SNR),£5.00,5.0,5.2,Smarkets,2%,false,£3.76,settled,sky-dec,Sky Bet Club
";
        let csv_import_1: Value = client
            .post(format!("{}/api/data/import/bets-csv", server_b.base))
            .header(header::COOKIE, &cookie_b)
            .header("x-matched-better", "web")
            .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
            .body(converted_csv)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(csv_import_1["imported"], 2);
        assert_eq!(csv_import_1["created_books"], 1);

        // Re-importing the same CSV is idempotent (0 new, 2 updated).
        let csv_import_2: Value = client
            .post(format!("{}/api/data/import/bets-csv", server_b.base))
            .header(header::COOKIE, &cookie_b)
            .header("x-matched-better", "web")
            .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
            .body(converted_csv)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(csv_import_2["imported"], 0);
        assert_eq!(csv_import_2["updated"], 2);
        assert_eq!(csv_import_2["created_books"], 0);
    }

    #[tokio::test]
    async fn gubbing_bookie_removes_daily_offers_and_pending_todos_automatically() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        // Create Coral and linked sister firm Ladbrokes as Good bookmakers.
        for payload in [
            json!({ "name": "Coral", "feed": "coral", "category": "good" }),
            json!({ "name": "Ladbrokes", "feed": "ladbrokes_uk", "category": "good", "related_to": "coral" }),
        ] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&payload)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        // Configure daily offers, pending to-dos, and weekly clubs for both bookmakers.
        for (book_id, title) in [("coral", "Rewards Grabber"), ("ladbrokes", "Instant Spins")] {
            let daily = client
                .put(format!("{}/api/books/{book_id}/daily-offer", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({
                    "enabled": true,
                    "title": title,
                    "kind": "spinner",
                    "url": "https://example.com/spinner",
                    "notes": "Daily spin"
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(daily.status(), StatusCode::OK);

            let task = client
                .post(format!("{}/api/tasks", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({
                    "book": book_id,
                    "title": format!("{book_id} Free Bet"),
                    "mode": "freebet",
                    "stake": 5.0
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(task.status(), StatusCode::CREATED);

            let club = client
                .post(format!("{}/api/clubs", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({
                    "book": book_id,
                    "title": format!("{book_id} Weekly Club"),
                    "qualifying": 1,
                    "qualifying_stake": 10.0,
                    "free": 1,
                    "free_stake": 5.0
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(club.status(), StatusCode::CREATED);
        }

        // Before gubbing: both appear in Daily offers, To-dos, and Bet clubs.
        let daily_before: Value = client
            .get(format!("{}/api/daily-offers", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(daily_before["total"], 2);
        let tasks_before: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tasks_before.as_array().unwrap().len(), 2);

        // Mark Coral as Gubbed -> Coral is removed from Daily offers, To-dos, and Clubs automatically.
        let gub = client
            .put(format!("{}/api/books/coral", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "gubbed" }))
            .send()
            .await
            .unwrap();
        assert_eq!(gub.status(), StatusCode::NO_CONTENT);

        let daily_after_coral: Value = client
            .get(format!("{}/api/daily-offers", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(daily_after_coral["total"], 1);
        assert_eq!(daily_after_coral["items"][0]["book"], "ladbrokes");

        let tasks_after_coral: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tasks_after_coral.as_array().unwrap().len(), 1);
        assert_eq!(tasks_after_coral[0]["value"]["book"], "ladbrokes");

        let clubs_after_coral: Value = client
            .get(format!("{}/api/clubs", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(clubs_after_coral["clubs"].as_array().unwrap().len(), 1);
        assert_eq!(clubs_after_coral["clubs"][0]["value"]["book"], "ladbrokes");

        // Adding a daily offer to a gubbed bookmaker is rejected.
        let blocked_daily = client
            .put(format!("{}/api/books/coral/daily-offer", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "enabled": true,
                "title": "Rewards Grabber",
                "kind": "spinner",
                "url": "",
                "notes": ""
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked_daily.status(), StatusCode::BAD_REQUEST);

        // Enabling share_linked_blocks automatically removes linked sister firm Ladbrokes too.
        let mut settings_payload: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        settings_payload["value"]["share_linked_blocks"] = json!(true);
        let save_settings = client
            .put(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "provider": settings_payload["provider"],
                "value": settings_payload["value"]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_settings.status(), StatusCode::NO_CONTENT);

        let daily_after_linked: Value = client
            .get(format!("{}/api/daily-offers", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(daily_after_linked["total"], 0);

        let tasks_after_linked: Value = client
            .get(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tasks_after_linked.as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn propline_key_limits_and_saved_snapshot_matching() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let propline_key = format!("plkey-{}", store::id());
        let save_key = client
            .put(format!("{}/api/settings/keys/propline", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "key": propline_key }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_key.status(), StatusCode::NO_CONTENT);

        let save_limits = client
            .put(format!("{}/api/settings/api-limits", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "the_odds_api": 500, "oddspapi": 250, "propline": 1500 }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_limits.status(), StatusCode::NO_CONTENT);

        let current: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let save_settings = client
            .put(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "provider": "propline",
                "value": current["value"]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(save_settings.status(), StatusCode::NO_CONTENT);

        let settings_body: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings_body["provider"], "propline");
        assert_eq!(settings_body["keys"]["propline"], true);
        assert_eq!(settings_body["api_limits"]["propline"], 1500);
        let usage = settings_body["api_usage"].as_array().unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0]["provider"], "propline");
        assert_eq!(usage[0]["period"], "daily");
        assert_eq!(usage[0]["active"], true);
        assert_eq!(usage[0]["limit"], 1500);
        assert_eq!(usage[0]["spent"], 0);
        assert_eq!(usage[0]["resets_on"], settings_body["daily_quota_resets_on"]);

        let propline_budget = odds::Budget::new(
            &server.store,
            settings::Source::PropLine,
            &propline_key,
            1500,
        );
        propline_budget.reconcile_daily(Some(995), Some(5)).unwrap();
        propline_budget.reserve(5).unwrap();

        let book_res = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Ladbrokes", "feed": "ladbrokes", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(book_res.status(), StatusCode::CREATED);

        let now = Utc::now();
        let db = server.store.open().unwrap();
        store::put(
            &db,
            "odds",
            "propline/soccer_epl/ladbrokes/smarkets",
            &json!({
                "fetched_at": now,
                "events": [{
                    "id": "pl-evt-1",
                    "home_team": "Arsenal",
                    "away_team": "Chelsea",
                    "commence_time": now + Duration::hours(6),
                    "bookmakers": [
                        {
                            "key": "ladbrokes",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h",
                                "last_update": now,
                                "outcomes": [
                                    { "name": "Arsenal", "price": 2.10, "last_update": now, "bet_limit": null }
                                ]
                            }]
                        },
                        {
                            "key": "smarkets",
                            "last_update": now,
                            "markets": [{
                                "key": "h2h_lay",
                                "last_update": now,
                                "outcomes": [
                                    { "name": "Arsenal", "price": 2.12, "last_update": now, "bet_limit": 250.0 }
                                ]
                            }]
                        }
                    ]
                }]
            }),
        )
        .unwrap();

        // Default odds matches search (no league specified, next_3_days / all football)
        let default_board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "ladbrokes", "sport": "football", "next_3_days": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(default_board["provider"], "propline");
        let rows = default_board["matches"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["selection"], "Arsenal");
        assert_eq!(rows[0]["status"], "ready");
        assert_eq!(rows[0]["available"], 250.0);

        // Counter reflects spent, remaining, limit, and last_refreshed_at
        let counted: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let counted_usage = counted["api_usage"].as_array().unwrap();
        assert_eq!(counted_usage[0]["provider"], "propline");
        assert_eq!(counted_usage[0]["period"], "daily");
        assert_eq!(counted_usage[0]["spent"], 10);
        assert_eq!(counted_usage[0]["remaining"], 990);
        assert_eq!(counted_usage[0]["limit"], 1500);
        assert!(counted_usage[0]["last_refreshed_at"].is_string());

        // Removing the API key removes PropLine from keys and usage counter
        let delete_key = client
            .delete(format!("{}/api/settings/keys/propline", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(delete_key.status(), StatusCode::NO_CONTENT);
        let after_delete: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after_delete["keys"]["propline"], false);
        assert_eq!(after_delete["api_usage"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn board_lists_configured_api_providers_and_switches_provider() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let book_res = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(book_res.status(), StatusCode::CREATED);

        // Switching to an unconfigured API supplier is rejected.
        let unconfigured = client
            .put(format!("{}/api/settings/provider", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "provider": "oddspapi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(unconfigured.status(), StatusCode::BAD_REQUEST);

        // Configure all three REST API suppliers using runtime-generated test keys.
        let odds_key = format!("oddskey-{}", store::id());
        let papi_key = format!("papikey-{}", store::id());
        let propline_key = format!("plkey-{}", store::id());
        for (source, key) in [
            ("the_odds_api", &odds_key),
            ("oddspapi", &papi_key),
            ("propline", &propline_key),
        ] {
            let res = client
                .put(format!("{}/api/settings/keys/{source}", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "key": key }))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NO_CONTENT);
        }

        // Searching saved odds with no matches returns all configured API suppliers.
        let board_before: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board_before["provider"], "the_odds_api");
        assert_eq!(board_before["matches"].as_array().unwrap().len(), 0);
        let providers = board_before["available_providers"].as_array().unwrap();
        assert_eq!(providers.len(), 3);
        assert_eq!(providers[0]["id"], "the_odds_api");
        assert_eq!(providers[0]["active"], true);
        assert_eq!(providers[1]["id"], "oddspapi");
        assert_eq!(providers[1]["active"], false);
        assert_eq!(providers[2]["id"], "propline");
        assert_eq!(providers[2]["active"], false);

        // Switch active supplier to propline via PUT /api/settings/provider.
        let switch_res = client
            .put(format!("{}/api/settings/provider", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "provider": "propline" }))
            .send()
            .await
            .unwrap();
        assert_eq!(switch_res.status(), StatusCode::NO_CONTENT);

        let board_after: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(board_after["provider"], "propline");
        let after_providers = board_after["available_providers"].as_array().unwrap();
        assert_eq!(after_providers[0]["active"], false);
        assert_eq!(after_providers[1]["active"], false);
        assert_eq!(after_providers[2]["active"], true);
    }

    #[tokio::test]
    async fn sports_catalog_adapts_to_active_provider_and_propline_links_direct_feeds() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let odds_key = format!("oddskey-{}", store::id());
        let propline_key = format!("plkey-{}", store::id());
        let papi_key = format!("papikey-{}", store::id());
        for (source, key) in [
            ("the_odds_api", &odds_key),
            ("propline", &propline_key),
            ("oddspapi", &papi_key),
        ] {
            let res = client
                .put(format!("{}/api/settings/keys/{source}", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "key": key }))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NO_CONTENT);
        }

        // Default The Odds API sports catalog uses soccer_efl_champ.
        let toa_settings: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let toa_leagues = toa_settings["leagues"].as_array().unwrap();
        assert!(toa_leagues.iter().any(|item| item[0] == "soccer_efl_champ"));

        // Switching to OddsPapi restricts sports catalog to Premier League (soccer_epl).
        let to_papi = client
            .put(format!("{}/api/settings/provider", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "provider": "oddspapi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(to_papi.status(), StatusCode::NO_CONTENT);
        let papi_settings: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let papi_leagues = papi_settings["leagues"].as_array().unwrap();
        assert_eq!(papi_leagues.len(), 1);
        assert_eq!(papi_leagues[0][0], "soccer_epl");

        // Switching to PropLine feeds PropLine's canonical sport/league keys.
        let to_propline = client
            .put(format!("{}/api/settings/provider", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "provider": "propline" }))
            .send()
            .await
            .unwrap();
        assert_eq!(to_propline.status(), StatusCode::NO_CONTENT);
        let pl_settings: Value = client
            .get(format!("{}/api/settings", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let pl_leagues = pl_settings["leagues"].as_array().unwrap();
        assert!(pl_leagues.iter().any(|item| item[0] == "soccer_championship"));
        assert!(pl_leagues.iter().any(|item| item[0] == "football_nfl"));
        assert!(pl_leagues.iter().any(|item| item[0] == "hockey_nhl"));
        assert!(pl_leagues.iter().any(|item| item[0] == "horse_racing"));

        // Betano resolves directly on PropLine via betano_uk copy book; an unlinked bookmaker
        // (e.g. Betfred) surfaces Betano as a direct-feed similar-book candidate before first sync.
        for (name, feed) in [("Betano", "betano"), ("Betfred", "betfred")] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "name": name, "feed": feed, "category": "good" }))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        let betano_board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "betano", "league": "soccer_championship" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(betano_board["feed_linked"], true);

        let betfred_board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "betfred", "league": "soccer_championship" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(betfred_board["feed_linked"], false);
        assert_eq!(
            betfred_board["similar_books"],
            json!([{ "id": "betano", "name": "Betano", "fixtures": 0 }])
        );

        let link_res = client
            .put(format!("{}/api/books/betfred/link", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "related_to": "betano",
                "league": "soccer_championship",
                "provider": "propline"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(link_res.status(), StatusCode::NO_CONTENT);

        let betfred_linked: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "betfred", "league": "soccer_championship" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(betfred_linked["feed_linked"], true);
        assert_eq!(betfred_linked["mapped_from"], "Betano");
    }

    #[tokio::test]
    async fn propline_horse_racing_enforces_coverage_and_matches_single_label_races() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let propline_key = format!("plkey-{}", store::id());
        let key_res = client
            .put(format!("{}/api/settings/keys/propline", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "key": propline_key }))
            .send()
            .await
            .unwrap();
        assert_eq!(key_res.status(), StatusCode::NO_CONTENT);

        for body in [
            json!({ "name": "Paddy Power", "feed": "paddypower", "category": "good" }),
            json!({ "name": "10bet", "feed": "10bet", "category": "good", "related_to": "paddypower" }),
            json!({ "name": "TAB AU", "feed": "tab_au", "category": "good" }),
        ] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&body)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        // Default exchange is Smarkets: PropLine horse racing reports no Smarkets racing feed,
        // suggests Betfair Exchange, surfaces a clear coverage_note, and blocks refresh.
        let smarkets_racing: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "league": "horse_racing" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(smarkets_racing["provider"], "propline");
        assert_eq!(smarkets_racing["exchange_linked"], false);
        assert_eq!(
            smarkets_racing["similar_exchanges"],
            json!([{ "id": "betfair_ex_uk", "name": "Betfair Exchange", "fixtures": 0 }])
        );
        assert!(smarkets_racing["coverage_note"].as_str().unwrap().contains("Betfair Exchange"));

        let blocked_refresh = client
            .post(format!("{}/api/matches/refresh", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "league": "horse_racing" }))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked_refresh.status(), StatusCode::BAD_REQUEST);

        // Smarkets still works directly for football on PropLine via 10bet -> Paddy Power.
        let smarkets_football: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(smarkets_football["exchange_linked"], true);
        assert_eq!(smarkets_football["feed_linked"], true);
        assert_eq!(smarkets_football["mapped_from"], "Paddy Power");
        assert!(smarkets_football.get("coverage_note").is_none());

        // Set Betfair Exchange as matched exchange: 10bet (correlated with Paddy Power) now
        // links to PropLine's Betfair Exchange racing reference feed, permits refresh, and
        // matches UK & Irish races cleanly.
        let match_ex = client
            .put(format!("{}/api/settings/matched-exchange", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "matched_exchange": "betfair_ex_uk" }))
            .send()
            .await
            .unwrap();
        assert_eq!(match_ex.status(), StatusCode::NO_CONTENT);

        let tenbet_bf_racing: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "league": "horse_racing" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tenbet_bf_racing["exchange_linked"], true);
        assert_eq!(tenbet_bf_racing["mapped_exchange"], "Betfair Exchange");
        assert_eq!(tenbet_bf_racing["feed_linked"], true);
        assert_eq!(
            tenbet_bf_racing["mapped_from"],
            odds::cache::PROPLINE_RACING_REFERENCE_LABEL
        );
        assert!(tenbet_bf_racing["coverage_note"]
            .as_str()
            .unwrap()
            .contains("Betfair Exchange reference"));

        // Refresh estimate succeeds for 10bet correlated with Paddy Power on horse racing.
        let racing_estimate_res = client
            .post(format!("{}/api/matches/refresh", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "league": "horse_racing" }))
            .send()
            .await
            .unwrap();
        assert_eq!(racing_estimate_res.status(), StatusCode::OK);
        let racing_estimate: Value = racing_estimate_res.json().await.unwrap();
        assert_eq!(racing_estimate["cost"], 1);
        assert_eq!(racing_estimate["mapped_exchange"], "Betfair Exchange");

        let now = Utc::now();
        let uk_race_snapshot = odds::cache::Snapshot {
            fetched_at: now - Duration::minutes(1),
            events: vec![odds::cache::Event {
                id: "pl-uk-race-1".into(),
                home_team: "Kempton 14:30".into(),
                away_team: String::new(),
                commence_time: now + Duration::hours(2),
                bookmakers: vec![
                    odds::cache::Firm {
                        key: "betfair_ex".into(),
                        last_update: Some(now - Duration::minutes(1)),
                        link: None,
                        markets: vec![odds::cache::Market {
                            key: "h2h".into(),
                            last_update: Some(now - Duration::minutes(1)),
                            link: None,
                            outcomes: vec![odds::cache::Outcome {
                                name: "Galopin Des Champs".into(),
                                price: 3.4,
                                last_update: Some(now - Duration::minutes(1)),
                                bet_limit: None,
                                link: None,
                            }],
                        }],
                    },
                    odds::cache::Firm {
                        key: "betfair_ex_uk".into(),
                        last_update: Some(now - Duration::minutes(1)),
                        link: None,
                        markets: vec![odds::cache::Market {
                            key: "h2h_lay".into(),
                            last_update: Some(now - Duration::minutes(1)),
                            link: None,
                            outcomes: vec![odds::cache::Outcome {
                                name: "Galopin Des Champs".into(),
                                price: 3.45,
                                last_update: Some(now - Duration::minutes(1)),
                                bet_limit: Some(500.0),
                                link: None,
                            }],
                        }],
                    },
                ],
            }],
        };
        let db = server.store.open().unwrap();
        store::put(
            &db,
            "odds",
            "propline/horse_racing/betfair_ex/betfair_ex_uk",
            &uk_race_snapshot,
        )
        .unwrap();

        let tenbet_matches: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "10bet", "sport": "horse_racing" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tenbet_matches["feed_linked"], true);
        let tenbet_rows = tenbet_matches["matches"].as_array().unwrap();
        assert_eq!(tenbet_rows.len(), 1);
        assert_eq!(tenbet_rows[0]["event"], "Kempton 14:30");
        assert_eq!(tenbet_rows[0]["selection"], "Galopin Des Champs");
        assert_eq!(tenbet_rows[0]["status"], "ready");
        assert_eq!(
            tenbet_rows[0]["links"]["back"]["url"],
            "https://www.10bet.co.uk/sports/"
        );

        let snapshot = odds::cache::Snapshot {
            fetched_at: now - Duration::minutes(2),
            events: vec![odds::cache::Event {
                id: "pl-race-1".into(),
                home_team: "Randwick R5".into(),
                away_team: String::new(),
                commence_time: now + Duration::hours(3),
                bookmakers: vec![
                    odds::cache::Firm {
                        key: "tab_au".into(),
                        last_update: Some(now - Duration::minutes(2)),
                        link: None,
                        markets: vec![odds::cache::Market {
                            key: "h2h".into(),
                            last_update: Some(now - Duration::minutes(2)),
                            link: None,
                            outcomes: vec![odds::cache::Outcome {
                                name: "3. Via Sistina (IRE)".into(),
                                price: 3.4,
                                last_update: Some(now - Duration::minutes(2)),
                                bet_limit: None,
                                link: None,
                            }],
                        }],
                    },
                    odds::cache::Firm {
                        key: "betfair_ex_uk".into(),
                        last_update: Some(now - Duration::minutes(2)),
                        link: None,
                        markets: vec![odds::cache::Market {
                            key: "h2h_lay".into(),
                            last_update: Some(now - Duration::minutes(2)),
                            link: None,
                            outcomes: vec![odds::cache::Outcome {
                                name: "Via Sistina".into(),
                                price: 3.45,
                                last_update: Some(now - Duration::minutes(2)),
                                bet_limit: Some(250.0),
                                link: None,
                            }],
                        }],
                    },
                ],
            }],
        };
        let db = server.store.open().unwrap();
        store::put(
            &db,
            "odds",
            "propline/horse_racing/tab_au/betfair_ex_uk",
            &snapshot,
        )
        .unwrap();

        let tab_racing: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "tabau", "league": "horse_racing" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tab_racing["exchange_linked"], true);
        assert_eq!(tab_racing["feed_linked"], true);
        assert!(tab_racing.get("coverage_note").is_none());
        let rows = tab_racing["matches"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["event"], "Randwick R5");
        assert_eq!(rows[0]["selection"], "3. Via Sistina (IRE)");
        assert_eq!(rows[0]["status"], "ready");
    }

    #[tokio::test]
    async fn live_auto_refresh_enforces_opt_in_cooldown_quota_and_reports_last_refreshed_at() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        let pl_key = format!("plkey-{}", store::id());
        let key_res = client
            .put(format!("{}/api/settings/keys/propline", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "key": pl_key }))
            .send()
            .await
            .unwrap();
        assert_eq!(key_res.status(), StatusCode::NO_CONTENT);

        let book_res = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "bet365", "feed": "bet365", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(book_res.status(), StatusCode::CREATED);

        // 1. Live refresh is disabled by default and fails closed with 403.
        let disabled = client
            .post(format!("{}/api/matches/refresh/live", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap();
        assert_eq!(disabled.status(), StatusCode::FORBIDDEN);

        // 2. Enable opt-in auto-refresh via dedicated toggle endpoint.
        let toggle: Value = client
            .put(format!("{}/api/settings/auto-refresh", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(toggle["auto_refresh_enabled"], true);

        // 3. Seed a 10-second-old cached snapshot; /api/matches & /api/accas report last_refreshed_at,
        // and /api/matches/refresh/live skips with "cooldown" (0 external requests!).
        let recent_at = Utc::now() - Duration::seconds(10);
        {
            let db = server.store.open().unwrap();
            store::put(
                &db,
                "odds",
                "propline/soccer_epl/bet365/smarkets",
                &json!({
                    "fetched_at": recent_at.to_rfc3339(),
                    "events": [{
                        "id": "evt-live-1",
                        "home_team": "Arsenal",
                        "away_team": "Chelsea",
                        "commence_time": (Utc::now() + Duration::hours(4)).to_rfc3339(),
                        "bookmakers": [
                            {
                                "key": "bet365",
                                "last_update": recent_at.to_rfc3339(),
                                "markets": [{
                                    "key": "h2h",
                                    "last_update": recent_at.to_rfc3339(),
                                    "outcomes": [{ "name": "Arsenal", "price": 2.1, "last_update": recent_at.to_rfc3339() }]
                                }]
                            },
                            {
                                "key": "smarkets",
                                "last_update": recent_at.to_rfc3339(),
                                "markets": [{
                                    "key": "h2h_lay",
                                    "last_update": recent_at.to_rfc3339(),
                                    "outcomes": [{ "name": "Arsenal", "price": 2.12, "last_update": recent_at.to_rfc3339(), "bet_limit": 200.0 }]
                                }]
                            }
                        ]
                    }]
                }),
            )
            .unwrap();
        }

        let matches_board: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(matches_board["last_refreshed_at"].as_str().is_some());

        let accas_board: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl", "legs": 2 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(accas_board["last_refreshed_at"].as_str().is_some());

        let cooldown: Value = client
            .post(format!("{}/api/matches/refresh/live", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(cooldown["refreshed"], false);
        assert_eq!(cooldown["skipped_reason"], "cooldown");
        assert!(cooldown["last_refreshed_at"].as_str().is_some());

        // 4. With an older snapshot and daily cap = 0, live refresh skips with "quota_limit"
        // and preserves the existing cached snapshot untouched.
        let stale_at = Utc::now() - Duration::minutes(3);
        {
            let db = server.store.open().unwrap();
            let mut snap: odds::cache::Snapshot =
                store::get(&db, "odds", "propline/soccer_epl/bet365/smarkets")
                    .unwrap()
                    .unwrap();
            snap.fetched_at = stale_at;
            store::put(&db, "odds", "propline/soccer_epl/bet365/smarkets", &snap).unwrap();
        }
        let cap_res = client
            .put(format!("{}/api/settings/api-limits", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "the_odds_api": 500, "oddspapi": 250, "propline": 0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(cap_res.status(), StatusCode::NO_CONTENT);

        let capped: Value = client
            .post(format!("{}/api/matches/refresh/live", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(capped["refreshed"], false);
        assert_eq!(capped["skipped_reason"], "quota_limit");

        // Cached snapshot was preserved untouched.
        let still_cached: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(still_cached["matches"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn accas_report_empty_expired_filtered_diagnostics_fallbacks_and_allow_todo_refresh() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        // Configure PropLine and The Odds API keys, with PropLine active.
        let pl_key = format!("plkey-{}", store::id());
        let toa_key = format!("toakey-{}", store::id());
        for (source, key) in [("propline", pl_key.as_str()), ("the_odds_api", toa_key.as_str())] {
            let res = client
                .put(format!("{}/api/settings/keys/{source}", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&json!({ "key": key }))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NO_CONTENT);
        }
        let sw = client
            .put(format!("{}/api/settings/provider", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "provider": "propline" }))
            .send()
            .await
            .unwrap();
        assert_eq!(sw.status(), StatusCode::NO_CONTENT);

        for body in [
            json!({ "id": "coral", "name": "Coral", "feed": "coral", "category": "good" }),
            json!({ "id": "bet365", "name": "bet365", "feed": "bet365", "category": "good" }),
            json!({ "id": "betfred", "name": "Betfred", "feed": "betfred", "category": "good" }),
        ] {
            let res = client
                .post(format!("{}/api/books", server.base))
                .header(header::COOKIE, &cookie)
                .header("x-matched-better", "web")
                .json(&body)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::CREATED);
        }

        // 1. Unlinked bookie on PropLine returns 200 with feed_linked=false & similar_books instead of 400.
        let unlinked: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "betfred", "sport": "football", "legs": 3 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(unlinked["feed_linked"], false);
        assert_eq!(unlinked["fixtures"], 0);
        assert!(unlinked["similar_books"].as_array().unwrap().len() >= 2);
        assert_eq!(unlinked["available_providers"].as_array().unwrap().len(), 2);

        // 2. Linked bookie with no saved snapshots reports saved_snapshots=0, fresh_snapshots=0.
        let empty: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "sport": "football", "league": "soccer_epl", "legs": 3 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(empty["feed_linked"], true);
        assert_eq!(empty["fixtures"], 0);
        assert_eq!(empty["saved_snapshots"], 0);
        assert_eq!(empty["fresh_snapshots"], 0);
        assert_eq!(empty["expired_fixtures"], 0);
        assert_eq!(empty["filtered_fixtures"], 0);

        // 3. Expired saved snapshot reports saved_snapshots=1, fresh_snapshots=0, expired_fixtures=2.
        let now = Utc::now();
        let make_event = |id: &str, home: &str, away: &str, book_key: &str, at: chrono::DateTime<Utc>| {
            json!({
                "id": id,
                "home_team": home,
                "away_team": away,
                "commence_time": (now + Duration::hours(12)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": book_key,
                        "last_update": at.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": at.to_rfc3339(),
                            "outcomes": [{ "name": home, "price": 2.0, "last_update": at.to_rfc3339() }]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": at.to_rfc3339(),
                        "markets": [{
                            "key": "h2h_lay",
                            "last_update": at.to_rfc3339(),
                            "outcomes": [{ "name": home, "price": 2.04, "last_update": at.to_rfc3339(), "bet_limit": 100.0 }]
                        }]
                    }
                ]
            })
        };
        let expired_at = now - Duration::hours(8);
        {
            let db = server.store.open().unwrap();
            store::put(
                &db,
                "odds",
                "propline/soccer_epl/coral/smarkets",
                &json!({
                    "fetched_at": expired_at.to_rfc3339(),
                    "events": [
                        make_event("e1", "Arsenal", "Chelsea", "coral", expired_at),
                        make_event("e2", "Liverpool", "Everton", "coral", expired_at),
                    ]
                }),
            )
            .unwrap();
        }
        let expired: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "sport": "football", "league": "soccer_epl", "legs": 2 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(expired["fixtures"], 0);
        assert_eq!(expired["saved_snapshots"], 1);
        assert_eq!(expired["fresh_snapshots"], 0);
        assert_eq!(expired["expired_fixtures"], 2);

        // 4. Fresh snapshot where strict min_leg filters out all fixtures reports filtered_fixtures=2.
        {
            let db = server.store.open().unwrap();
            store::put(
                &db,
                "odds",
                "propline/soccer_epl/bet365/smarkets",
                &json!({
                    "fetched_at": now.to_rfc3339(),
                    "events": [
                        make_event("f1", "Arsenal", "Chelsea", "bet365", now),
                        make_event("f2", "Liverpool", "Everton", "bet365", now),
                    ]
                }),
            )
            .unwrap();
        }
        let filtered: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "bet365", "sport": "football", "league": "soccer_epl",
                "legs": 2, "min_leg": 5.0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(filtered["fixtures"], 0);
        assert_eq!(filtered["fresh_snapshots"], 1);
        assert_eq!(filtered["filtered_fixtures"], 2);

        // 5. Reference book fallback populates Coral accas from bet365 when Coral is expired.
        {
            let db = server.store.open().unwrap();
            store::put(
                &db,
                "settings",
                "placement",
                &json!({ "reference_book": "bet365" }),
            )
            .unwrap();
        }
        let fallback: Value = client
            .post(format!("{}/api/accas", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "coral", "sport": "football", "league": "soccer_epl", "legs": 2 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(fallback["fixtures"], 2);
        assert_eq!(fallback["mapped_from"], "bet365");
        assert_eq!(fallback["accas"].as_array().unwrap().len(), 1);

        // 6. Refresh estimate succeeds for an Accumulator to-do (no longer rejected as Format::Single).
        let created_todo: Value = client
            .post(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Weekend Treble",
                "mode": "qualifying",
                "stake": 10.0,
                "format": "accumulator",
                "acca": { "legs": 3, "min_leg": 1.2, "min_combined": 3.0 },
                "plan": { "league": "soccer_epl" }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let todo_id = created_todo["id"].as_str().unwrap();
        let est_res = client
            .post(format!("{}/api/matches/refresh", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "sport": "football",
                "league": "soccer_epl",
                "task_id": todo_id,
                "mode": "qualifying",
                "stake": 10.0
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(est_res.status(), StatusCode::OK);
        let estimate: Value = est_res.json().await.unwrap();
        assert_eq!(estimate["provider"], "propline");
        assert_eq!(estimate["cost"], 1);
    }

    #[tokio::test]
    async fn user_profiles_isolate_bookies_and_share_odds_cache() {
        let password = format!("pw-{}", store::id());
        let server = spawn_test_server(&password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, &password).await;

        // 1. Default profile is active initially and can be named cleanly.
        let initial: Value = client
            .get(format!("{}/api/profiles", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(initial["active_id"], "default");
        assert_eq!(initial["items"].as_array().unwrap().len(), 1);

        let renamed: Value = client
            .put(format!("{}/api/profiles/default", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Tom" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(renamed["active_name"], "Tom");

        // 2. Seed bookies, balance, to-do, and shared odds snapshot under Tom (default).
        {
            let db = server.store.open().unwrap();
            let now = Utc::now();
            store::put(
                &db,
                "book",
                "bet365",
                &books::Book {
                    name: "bet365".into(),
                    feed: "bet365".into(),
                    status: books::Status::Known,
                    related_to: None,
                    details: Default::default(),
                },
            )
            .unwrap();
            store::put(
                &db,
                "book",
                "coral",
                &books::Book {
                    name: "Coral".into(),
                    feed: "coral".into(),
                    status: books::Status::Known,
                    related_to: None,
                    details: Default::default(),
                },
            )
            .unwrap();
            store::put(
                &db,
                "settings",
                "football",
                &json!({ "provider": "the_odds_api" }),
            )
            .unwrap();
            let snapshot = odds::cache::Snapshot {
                fetched_at: now,
                events: vec![odds::cache::Event {
                    id: "evt-shared-1".into(),
                    home_team: "Arsenal".into(),
                    away_team: "Chelsea".into(),
                    commence_time: now + Duration::hours(6),
                    bookmakers: vec![
                        odds::cache::Firm {
                            key: "bet365".into(),
                            last_update: Some(now),
                            markets: vec![odds::cache::Market {
                                key: "h2h".into(),
                                last_update: Some(now),
                                outcomes: vec![odds::cache::Outcome {
                                    name: "Arsenal".into(),
                                    price: 2.1,
                                    last_update: Some(now),
                                    bet_limit: None,
                                    link: None,
                                }],
                                link: None,
                            }],
                            link: None,
                        },
                        odds::cache::Firm {
                            key: "smarkets".into(),
                            last_update: Some(now),
                            markets: vec![odds::cache::Market {
                                key: "h2h_lay".into(),
                                last_update: Some(now),
                                outcomes: vec![odds::cache::Outcome {
                                    name: "Arsenal".into(),
                                    price: 2.12,
                                    last_update: Some(now),
                                    bet_limit: Some(500.0),
                                    link: None,
                                }],
                                link: None,
                            }],
                            link: None,
                        },
                    ],
                }],
            };
            store::put(&db, "odds", "soccer_epl/bet365/smarkets", &snapshot).unwrap();
        }
        let bal_res = client
            .put(format!("{}/api/books/bet365/balance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "balance": 125.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(bal_res.status(), StatusCode::OK);

        // 3. Duplicate name (case-insensitive) is rejected with 409 Conflict.
        let dup_res = client
            .post(format!("{}/api/profiles", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "tom", "book_seed": "empty" }))
            .send()
            .await
            .unwrap();
        assert_eq!(dup_res.status(), StatusCode::CONFLICT);

        // 4. Create Partner with fresh_prospective bookies list and switch immediately.
        let create_res = client
            .post(format!("{}/api/profiles", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "name": "Partner",
                "book_seed": "fresh_prospective",
                "switch_to": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::CREATED);
        let board: Value = create_res.json().await.unwrap();
        let partner_id = board["active_id"].as_str().unwrap().to_owned();
        assert_ne!(partner_id, "default");
        assert_eq!(board["active_name"], "Partner");
        assert_eq!(board["items"].as_array().unwrap().len(), 2);

        // Partner starts with Tom's 2 bookies reset to Prospective and £0 balance.
        let partner_dir: Value = client
            .get(format!("{}/api/books/directory", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let p_items = partner_dir.as_array().unwrap();
        assert_eq!(p_items.len(), 2);
        assert!(p_items.iter().all(|row| row["value"]["category"] == "prospective"));
        assert!(p_items.iter().all(|row| row["value"]["balance"].is_null()));

        // 5. Partner promotes bet365 to Good, adds a Partner-only bookie, and matches shared odds cache.
        let edit_res = client
            .put(format!("{}/api/books/bet365", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "bet365", "feed": "bet365", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(edit_res.status(), StatusCode::NO_CONTENT);

        let add_sky = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Sky Bet", "feed": "skybet", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_sky.status(), StatusCode::CREATED);

        let shared_matches: Value = client
            .post(format!("{}/api/matches", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "book": "bet365", "league": "soccer_epl", "stake": 10.0 }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(shared_matches["matches"].as_array().unwrap().len(), 1);
        assert_eq!(shared_matches["matches"][0]["selection"], "Arsenal");

        // 6. Switch back to Tom and confirm Tom's bookies and balance are isolated.
        let back: Value = client
            .post(format!("{}/api/profiles/select", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "id": "default" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(back["active_id"], "default");
        assert_eq!(back["active_name"], "Tom");

        let tom_dir: Value = client
            .get(format!("{}/api/books/directory", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let t_items = tom_dir.as_array().unwrap();
        assert_eq!(t_items.len(), 2);
        assert!(t_items.iter().all(|row| row["id"] != "skybet"));
        let tom_bet365 = t_items.iter().find(|row| row["id"] == "bet365").unwrap();
        assert_eq!(tom_bet365["value"]["balance"], 125.0);

        // 7. Default profile cannot be deleted; deleting active Partner switches back to Tom cleanly.
        let del_default = client
            .delete(format!("{}/api/profiles/default", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(del_default.status(), StatusCode::BAD_REQUEST);

        let _ = client
            .post(format!("{}/api/profiles/select", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "id": &partner_id }))
            .send()
            .await
            .unwrap();
        let del_partner = client
            .delete(format!("{}/api/profiles/{partner_id}", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .send()
            .await
            .unwrap();
        assert_eq!(del_partner.status(), StatusCode::OK);
        let after_del: Value = del_partner.json().await.unwrap();
        assert_eq!(after_del["active_id"], "default");
        assert_eq!(after_del["items"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn overall_multi_user_aggregates_and_enforces_visibility_controls() {
        let password = "integration-test-password-overall";
        let server = spawn_test_server(password).await;
        let client = reqwest::Client::new();
        let cookie = sign_in(&client, &server.base, password).await;

        // 1. Rename default profile to Tom, add a bookie with balance, a settled bet, and a pending task.
        let rename_res = client
            .put(format!("{}/api/profiles/default", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Tom" }))
            .send()
            .await
            .unwrap();
        assert_eq!(rename_res.status(), StatusCode::OK);

        let tom_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Coral", "feed": "coral", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(tom_book.status(), StatusCode::CREATED);

        let tom_bal = client
            .put(format!("{}/api/books/coral/balance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "balance": 120.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(tom_bal.status(), StatusCode::OK);

        let tom_bet_res = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": "00000000000000000000000000000a01",
                "book": "coral",
                "event": "Arsenal v Chelsea",
                "selection": "Arsenal",
                "exchange": "smarkets",
                "league": "soccer_epl",
                "prices": {
                    "back": 3.0, "lay": 3.1, "stake": 10.0, "commission": 0.0, "mode": "freebet"
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(tom_bet_res.status(), StatusCode::OK);

        let tom_settle = client
            .put(format!("{}/api/bets/00000000000000000000000000000a01/settlement", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "net": 6.45, "bookmaker_withdrawal": 20.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(tom_settle.status(), StatusCode::NO_CONTENT);

        let tom_task = client
            .post(format!("{}/api/tasks", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "book": "coral",
                "title": "Tom daily reload",
                "mode": "qualifying",
                "stake": 10.0,
                "plan": { "filters": { "min_back": 2.0 } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(tom_task.status(), StatusCode::CREATED);

        // 2. Create Becci profile, add a bookie with balance and an open bet.
        let becci_res = client
            .post(format!("{}/api/profiles", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "name": "Becci",
                "book_seed": "empty",
                "switch_to": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(becci_res.status(), StatusCode::CREATED);
        let becci_board: Value = becci_res.json().await.unwrap();
        let becci_id = becci_board["active_id"].as_str().unwrap().to_owned();

        let becci_book = client
            .post(format!("{}/api/books", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "name": "Sky Bet", "feed": "skybet", "category": "good" }))
            .send()
            .await
            .unwrap();
        assert_eq!(becci_book.status(), StatusCode::CREATED);

        let becci_bal = client
            .put(format!("{}/api/books/skybet/balance", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "balance": 55.0 }))
            .send()
            .await
            .unwrap();
        assert_eq!(becci_bal.status(), StatusCode::OK);

        let becci_bet_res = client
            .post(format!("{}/api/bets", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "id": "00000000000000000000000000000b01",
                "book": "skybet",
                "event": "Liverpool v Everton",
                "selection": "Liverpool",
                "exchange": "smarkets",
                "league": "soccer_epl",
                "prices": {
                    "back": 4.0, "lay": 4.1, "stake": 10.0, "commission": 0.0, "mode": "freebet"
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(becci_bet_res.status(), StatusCode::OK);

        // 3. GET /api/overall aggregates both users cleanly.
        let initial: Value = client
            .get(format!("{}/api/overall", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(initial["totals"]["included_users"], 2);
        assert_eq!(initial["totals"]["total_users"], 2);
        assert_eq!(initial["totals"]["settled_count"], 1);
        assert_eq!(initial["totals"]["open_count"], 1);
        assert_eq!(initial["totals"]["hidden_bet_count"], 0);
        assert_eq!(initial["totals"]["pending_todos_count"], 1);
        assert_eq!(initial["totals"]["cash_pence"], 17_500);
        assert_eq!(initial["totals"]["pending_withdrawal_pence"], 2_000);
        assert_eq!(initial["bets"].as_array().unwrap().len(), 2);
        assert_eq!(initial["todos"].as_array().unwrap().len(), 1);
        assert_eq!(initial["balances"].as_array().unwrap().len(), 2);
        assert_eq!(initial["withdrawals"].as_array().unwrap().len(), 1);
        let initial_total_pence = initial["totals"]["total_pence"].as_i64().unwrap();
        assert!(initial_total_pence > 645);

        // 4. Hide Becci's bet via active-profile bet visibility endpoint; totals drop and bet is hidden by default.
        let hide_active = client
            .put(format!("{}/api/bets/00000000000000000000000000000b01/visibility", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "hidden": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(hide_active.status(), StatusCode::NO_CONTENT);

        let after_hide: Value = client
            .get(format!("{}/api/overall", server.base))
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after_hide["totals"]["open_count"], 0);
        assert_eq!(after_hide["totals"]["hidden_bet_count"], 1);
        assert_eq!(after_hide["totals"]["total_pence"], 645);
        assert!(after_hide["totals"]["total_pence"].as_i64().unwrap() < initial_total_pence);
        // Default include_hidden_bets is false so hidden bets are omitted from the list.
        assert_eq!(after_hide["bets"].as_array().unwrap().len(), 1);

        // Turning on include_hidden_bets lets the manager audit the hidden bet without adding it back to totals.
        let audit_res = client
            .put(format!("{}/api/overall/visibility", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "hidden_profiles": [],
                "show_profit": true,
                "show_bets": true,
                "show_todos": true,
                "show_balances": true,
                "show_withdrawals": true,
                "include_hidden_bets": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(audit_res.status(), StatusCode::OK);
        let audited: Value = audit_res.json().await.unwrap();
        assert_eq!(audited["totals"]["total_pence"], 645);
        assert_eq!(audited["bets"].as_array().unwrap().len(), 2);
        let hidden_row = audited["bets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["bet_id"] == "00000000000000000000000000000b01")
            .unwrap();
        assert_eq!(hidden_row["hidden_from_overall"], true);

        // 5. Turn off include_hidden_bets, show_todos, and show_withdrawals, and exclude Tom via PUT /api/overall/visibility.
        let vis_res = client
            .put(format!("{}/api/overall/visibility", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "hidden_profiles": ["default"],
                "show_profit": true,
                "show_bets": true,
                "show_todos": false,
                "show_balances": true,
                "show_withdrawals": false,
                "include_hidden_bets": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(vis_res.status(), StatusCode::OK);
        let filtered: Value = vis_res.json().await.unwrap();
        assert_eq!(filtered["totals"]["included_users"], 1);
        assert_eq!(filtered["totals"]["cash_pence"], 5_500);
        assert_eq!(filtered["bets"].as_array().unwrap().len(), 0);
        assert_eq!(filtered["todos"].as_array().unwrap().len(), 0);
        assert_eq!(filtered["withdrawals"].as_array().unwrap().len(), 0);
        assert_eq!(filtered["balances"].as_array().unwrap().len(), 1);

        // 6. Bulk unhide Becci's bets and verify via cross-profile endpoint that Tom's bet can also be toggled.
        let bulk_res = client
            .put(format!("{}/api/overall/bets/bulk-visibility", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "profile_id": &becci_id, "hidden": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(bulk_res.status(), StatusCode::OK);
        let after_bulk: Value = bulk_res.json().await.unwrap();
        assert_eq!(after_bulk["totals"]["hidden_bet_count"], 0);
        assert_eq!(after_bulk["bets"].as_array().unwrap().len(), 1);

        let hide_tom_bet = client
            .put(format!(
                "{}/api/overall/bets/default/00000000000000000000000000000a01/visibility",
                server.base
            ))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({ "hidden": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(hide_tom_bet.status(), StatusCode::OK);

        // Re-include Tom and confirm Tom's bet is counted as hidden while Becci's is visible.
        let restore_vis = client
            .put(format!("{}/api/overall/visibility", server.base))
            .header(header::COOKIE, &cookie)
            .header("x-matched-better", "web")
            .json(&json!({
                "hidden_profiles": [],
                "show_profit": true,
                "show_bets": true,
                "show_todos": true,
                "show_balances": true,
                "show_withdrawals": true,
                "include_hidden_bets": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(restore_vis.status(), StatusCode::OK);
        let restored: Value = restore_vis.json().await.unwrap();
        assert_eq!(restored["totals"]["included_users"], 2);
        assert_eq!(restored["totals"]["hidden_bet_count"], 1);
        assert_eq!(restored["totals"]["settled_count"], 0);
        assert_eq!(restored["totals"]["open_count"], 1);
        assert_eq!(restored["withdrawals"].as_array().unwrap().len(), 0);
        assert_eq!(restored["bets"].as_array().unwrap().len(), 2);
    }
}
