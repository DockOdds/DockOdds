mod odds_api;
mod papi;
mod quota;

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

pub fn client() -> StartupResult<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

pub fn estimate(source: Source) -> Result<(u32, &'static str)> {
    match source {
        Source::TheOddsApi => Ok((1, "credit")),
        Source::Oddspapi => Ok((2, "odds requests")),
        Source::Manual => Err(Error::bad("Manual entry uses no odds provider.")),
    }
}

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
            odds_api::fetch(client, league, feed, search.next_3_days, key, budget).await
        }
        Source::Oddspapi => papi::fetch(client, feed, key, budget).await,
        Source::Manual => Err(Error::bad("Manual entry uses no odds provider.")),
    }
}

pub fn unreachable(_: reqwest::Error) -> Error {
    Error(
        axum::http::StatusCode::BAD_GATEWAY,
        "The odds provider could not be reached or returned unreadable data.",
    )
}

pub fn check_response(response: &Response) -> Result<()> {
    if !response.status().is_success() {
        return Err(Error(
            axum::http::StatusCode::BAD_GATEWAY,
            "The odds provider rejected the request.",
        ));
    }
    Ok(())
}
