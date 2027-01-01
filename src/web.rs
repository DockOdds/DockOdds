//! ============================================================================
//! Module:      crate::web
//! Purpose:     Embedded static asset routes for the browser workspace.
//! Details:     Serves HTML, CSS, icons, and ES module JavaScript compiled into
//!              the binary via `include_str!` / `include_bytes!`.
//! ============================================================================

use axum::{
    Router,
    extract::Path,
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};

use crate::server::Shared;

/// Builds the Axum router serving embedded static web assets.
pub fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/app.css"),
                )
            }),
        )
        .route(
            "/dockodds.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    &include_bytes!("../web/dockodds.png")[..],
                )
            }),
        )
        .route(
            "/favicon.ico",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/x-icon")],
                    &include_bytes!("../web/favicon.ico")[..],
                )
            }),
        )
        .route("/{module}", get(script))
}

/// Serves an allowlisted ES module script or HTTP 404 for unknown paths.
async fn script(Path(file): Path<String>) -> Response {
    let body = match file.as_str() {
        "accas.js" => include_str!("../web/accas.js"),
        "app.js" => include_str!("../web/app.js"),
        "bookies.js" => include_str!("../web/bookies.js"),
        "calculator.js" => include_str!("../web/calculator.js"),
        "calculators.js" => include_str!("../web/calculators.js"),
        "clubs.js" => include_str!("../web/clubs.js"),
        "daily.js" => include_str!("../web/daily.js"),
        "gmail.js" => include_str!("../web/gmail.js"),
        "ledger.js" => include_str!("../web/ledger.js"),
        "matches.js" => include_str!("../web/matches.js"),
        "overall.js" => include_str!("../web/overall.js"),
        "settings.js" => include_str!("../web/settings.js"),
        "summaries.js" => include_str!("../web/summaries.js"),
        "tasks.js" => include_str!("../web/tasks.js"),
        "ui.js" => include_str!("../web/ui.js"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        body,
    )
        .into_response()
}
