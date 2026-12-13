//! ============================================================================
//! Module:      crate::odds::providers::odds_api
//! Purpose:     The Odds API v4 client with quota reservation and reconciliation.
//! Details:     Verifies remaining credits before fetching, requests `h2h`,
//!              bet limits, and deep links, and reconciles actual credit cost
//!              from `x-requests-remaining` and `x-requests-last` headers.
//! ============================================================================

use chrono::{Duration, Utc};
use reqwest::{Client, Response};

use crate::odds::cache::{Event, Feed, Snapshot};
use crate::server::Result;

use super::{Budget, check_response, unreachable};

const ORIGIN: &str = "https://api.the-odds-api.com/v4";

/// Fetches fresh back/lay decimal odds for `(league, feed)` from The Odds API v4.
pub async fn fetch(
    client: &Client,
    league: &str,
    feed: &Feed,
    limit_window: bool,
    window_hours: u16,
    key: &str,
    budget: &Budget<'_>,
) -> Result<Snapshot> {
    if budget
        .read()?
        .checked_at
        .is_none_or(|at| at <= Utc::now() - Duration::hours(6))
    {
        let response = client
            .get(format!("{ORIGIN}/sports/"))
            .header("x-api-key", key)
            .send()
            .await
            .map_err(unreachable)?;
        check_response(&response)?;
        budget.reconcile(header_number(&response, "x-requests-remaining"), None)?;
    }
    budget.reserve(1)?;
    let venues = format!("{},{}", feed.remote_back, feed.remote_lay);
    let now = Utc::now();
    let from = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let to = (now + Duration::hours(i64::from(window_hours)))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let mut query = vec![
        ("bookmakers", venues.as_str()),
        ("markets", "h2h"),
        ("oddsFormat", "decimal"),
        ("includeBetLimits", "true"),
        ("includeLinks", "true"),
    ];
    if limit_window {
        query.push(("commenceTimeFrom", from.as_str()));
        query.push(("commenceTimeTo", to.as_str()));
    }
    let response = client
        .get(format!("{ORIGIN}/sports/{league}/odds/"))
        .header("x-api-key", key)
        .query(&query)
        .send()
        .await
        .map_err(unreachable)?;
    let cost =
        header_number(&response, "x-requests-last").filter(|_| response.status().is_success());
    budget.reconcile(
        header_number(&response, "x-requests-remaining"),
        cost.map(|cost| (1, cost)),
    )?;
    check_response(&response)?;

    let mut events: Vec<Event> = response.json().await.map_err(unreachable)?;
    for event in &mut events {
        event
            .bookmakers
            .retain(|firm| firm.key == feed.back || firm.key == feed.lay);
    }
    Ok(Snapshot {
        fetched_at: Utc::now(),
        events,
    })
}

fn header_number(response: &Response, name: &str) -> Option<u32> {
    response.headers().get(name)?.to_str().ok()?.parse().ok()
}
