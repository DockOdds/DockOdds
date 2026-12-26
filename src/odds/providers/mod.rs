//! ============================================================================
//! Module:      crate::odds::providers
//! Purpose:     Provider HTTP client factory, cost estimation, and fetch dispatch.
//! Details:     Configures a 12-second no-redirect HTTP client and dispatches
//!              confirmed odds fetches to The Odds API or OddsPapi.
//! ============================================================================

mod odds_api;
mod papi;
mod quota;
mod sharpapi;

use std::time::Duration;

use reqwest::{Client, Response};

use crate::{
    StartupResult,
    server::{Error, Result},
    settings::Source,
};

use super::{
    Search,
    cache::{Feed, Snapshot},
};
pub use quota::Budget;

/// Builds the shared outbound HTTP client with a 12-second timeout and redirects disabled.
pub fn client() -> StartupResult<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Returns the per-feed credit/request cost estimate and unit label for `source`.
pub fn estimate(source: Source) -> Result<(u32, &'static str)> {
    match source {
        Source::TheOddsApi => Ok((1, "credit")),
        Source::Oddspapi => Ok((2, "odds requests")),
        Source::SharpApi => Ok((1, "request")),
        Source::Manual => Err(Error::bad("Manual entry uses no odds provider.")),
    }
}

/// Fetches a fresh odds snapshot from the selected provider after quota verification.
pub async fn fetch(
    client: &Client,
    search: &Search,
    league: &str,
    feed: &Feed,
    key: &str,
    budget: &Budget<'_>,
) -> Result<Snapshot> {
    match search.source {
        Source::TheOddsApi => {
            odds_api::fetch(
                client,
                league,
                feed,
                search.next_3_days,
                search.hours,
                key,
                budget,
            )
            .await
        }
        Source::Oddspapi => papi::fetch(client, feed, key, budget).await,
        Source::SharpApi => {
            sharpapi::fetch(
                client,
                league,
                feed,
                search.next_3_days,
                search.hours,
                key,
                budget,
            )
            .await
        }
        Source::Manual => Err(Error::bad("Manual entry uses no odds provider.")),
    }
}

/// Maps outbound transport or decode failures to a generic HTTP 502 error.
pub fn unreachable(_: reqwest::Error) -> Error {
    Error(
        axum::http::StatusCode::BAD_GATEWAY,
        "The odds provider could not be reached or returned unreadable data.",
    )
}

/// Converts any non-2xx provider HTTP response into an HTTP 502 error.
pub fn check_response(response: &Response) -> Result<()> {
    if !response.status().is_success() {
        return Err(Error(
            axum::http::StatusCode::BAD_GATEWAY,
            "The odds provider rejected the request.",
        ));
    }
    Ok(())
}
