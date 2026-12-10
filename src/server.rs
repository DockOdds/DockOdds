use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;

use crate::{auth::Auth, secrets::Secrets, store::Store};

pub struct App {
    pub store: Store,
    pub secrets: Secrets,
    pub auth: Auth,
}

pub type Shared = Arc<App>;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);

impl Error {
    pub fn bad(message: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, message)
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
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            crate::auth::require,
        ));

    Router::new()
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/login", post(crate::auth::login))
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
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'".parse().unwrap(),
    );
    response
}
