use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde_json::json;

use crate::{
    auth::Auth, books, calculator, ledger, maintenance, odds, secrets::Secrets,
    settings, store::Store, tasks,
};

pub struct App {
    pub store: Store,
    pub secrets: Secrets,
    pub auth: Auth,
    pub refresh: odds::refresh::Refresh,
    pub maintenance: maintenance::Maintenance,
}

pub type Shared = Arc<App>;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);

impl Error {
    pub fn bad(message: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, message)
    }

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

pub fn routes(app: Shared) -> Router {
    let private = Router::new()
        .route("/api/session", get(crate::auth::session))
        .route("/api/logout", post(crate::auth::logout))
        .route("/api/books", get(books::list).post(books::add))
        .route("/api/books/directory", get(books::directory))
        .route("/api/books/availability", get(odds::availability::list))
        .route("/api/books/{id}", put(books::edit))
        .route("/api/books/{id}/link", put(odds::availability::link))
        .route("/api/calculate", post(calculator::run))
        .route("/api/tasks", get(tasks::list).post(tasks::add))
        .route("/api/tasks/{id}", delete(tasks::remove))
        .route("/api/bets", get(ledger::list).post(ledger::log))
        .route("/api/ledger", get(ledger::review::report))
        .route("/api/bets/{id}/settlement", put(ledger::review::settle))
        .route(
            "/api/bets/{id}/withdrawals/{venue}",
            put(ledger::review::withdraw),
        )
        .route("/api/matches", post(odds::list))
        .route("/api/matches/select", post(odds::select))
        .route("/api/matches/refresh", post(odds::refresh::prepare))
        .route("/api/matches/refresh/confirm", post(odds::refresh::confirm))
        .route("/api/settings", get(settings::show).put(settings::save))
        .route(
            "/api/maintenance",
            get(maintenance::show).put(maintenance::save),
        )
        .route(
            "/api/settings/keys/{source}",
            put(settings::save_key).delete(settings::remove_key),
        )
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            crate::auth::require,
        ));

    Router::new()
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/login", post(crate::auth::login))
        .merge(crate::web::routes())
        .merge(private)
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn(response_headers))
        .with_state(app)
}

async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'".parse().unwrap(),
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
}
