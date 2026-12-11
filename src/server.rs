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
    auth::Auth, books, calculator, ledger, odds, secrets::Secrets, settings, store::Store, tasks,
};

pub struct App {
    pub store: Store,
    pub secrets: Secrets,
    pub auth: Auth,
    pub refresh: odds::refresh::Refresh,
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
