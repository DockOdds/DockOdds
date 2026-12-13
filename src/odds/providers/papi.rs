//! ============================================================================
//! Module:      crate::odds::providers::papi
//! Purpose:     OddsPapi v4 client with account plan verification and rate pacing.
//! Details:     Checks active plan coverage (football + both venues) and allowance
//!              via `/v4/account`, then fetches lay and back feeds separately
//!              with rate-limit pacing and joins matching fixtures.
//! ============================================================================

mod parse;

use std::{collections::HashMap, time::Duration};

use chrono::Utc;
use reqwest::Client;
use serde_json::Value;

use crate::{
    odds::cache::{Event, Feed, Snapshot},
    server::{Error, Result},
};

use super::{Budget, check_response, unreachable};

const ORIGIN: &str = "https://api.oddspapi.io/v4";

/// Fetches and joins fresh lay and back odds for Premier League fixtures from OddsPapi v4.
pub async fn fetch(
    client: &Client,
    feed: &Feed,
    key: &str,
    budget: &Budget<'_>,
) -> Result<Snapshot> {
    check_account(client, feed, key, budget).await?;
    budget.require(2)?;
    let lays = fetch_venue(client, feed.remote_lay, feed.lay, true, key, budget).await?;
    if lays.is_empty() {
        return Ok(Snapshot {
            fetched_at: Utc::now(),
            events: Vec::new(),
        });
    }

    tokio::time::sleep(Duration::from_millis(1050)).await;
    let backs = fetch_venue(client, &feed.remote_back, &feed.back, false, key, budget).await?;
    let events = join_venues(lays, backs)?;
    Ok(Snapshot {
        fetched_at: Utc::now(),
        events,
    })
}

async fn check_account(client: &Client, feed: &Feed, key: &str, budget: &Budget<'_>) -> Result<()> {
    let response = client
        .get(format!("{ORIGIN}/account"))
        .query(&[("apiKey", key)])
        .send()
        .await
        .map_err(unreachable)?;
    check_response(&response)?;
    let account: Value = response.json().await.map_err(unreachable)?;
    let plan = active_plan(&account)?;
    let covers_football = plan["sport_ids"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == 10));
    let books = &plan["bookmakers"];
    if !covers_football {
        return Err(Error::bad("The OddsPapi plan must cover football."));
    }
    if books.get(feed.remote_lay).is_none() {
        return Err(Error::bad(
            "OddsPapi does not cover this lay exchange. Choose a matched exchange in Odds matcher or Settings.",
        ));
    }
    if books.get(&feed.remote_back).is_none() {
        return Err(Error::bad(
            "The OddsPapi plan does not cover this bookmaker. Map similar prices to a covered bookmaker.",
        ));
    }
    let remaining = plan["request_limit"]
        .as_u64()
        .zip(plan["request_count"].as_u64())
        .map(|(limit, used)| u32::try_from(limit.saturating_sub(used)).unwrap_or(u32::MAX))
        .ok_or_else(|| Error::bad("OddsPapi did not return a verified request allowance."))?;
    budget.reconcile(Some(remaining), None)
}

fn active_plan(account: &Value) -> Result<&Value> {
    let plans: Vec<_> = account["subscriptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|plan| plan["is_active"] == true)
        .collect();
    let current = &account["current_subscription_id"];
    plans
        .iter()
        .copied()
        .find(|plan| !current.is_null() && &plan["subscription_id"] == current)
        .or(match plans.as_slice() {
            [plan] => Some(*plan),
            _ => None,
        })
        .ok_or_else(|| Error::bad("OddsPapi did not return a selected active plan."))
}

async fn fetch_venue(
    client: &Client,
    venue: &str,
    mapped: &str,
    lay: bool,
    key: &str,
    budget: &Budget<'_>,
) -> Result<Vec<Event>> {
    budget.reserve(1)?;
    let response = client
        .get(format!("{ORIGIN}/odds-by-tournaments"))
        .query(&[
            ("apiKey", key),
            ("tournamentIds", "17"),
            ("bookmaker", venue),
            ("language", "en"),
            ("verbosity", "3"),
        ])
        .send()
        .await
        .map_err(unreachable)?;
    check_response(&response)?;
    let body: Value = response.json().await.map_err(unreachable)?;
    parse::events(&body, venue, mapped, lay)
}

fn join_venues(lays: Vec<Event>, backs: Vec<Event>) -> Result<Vec<Event>> {
    let mut by_fixture: HashMap<_, _> = lays
        .into_iter()
        .map(|event| (event.id.clone(), event))
        .collect();
    let mut matched = Vec::new();
    for mut back in backs {
        let Some(lay) = by_fixture.remove(&back.id) else {
            continue;
        };
        if back.home_team != lay.home_team
            || back.away_team != lay.away_team
            || back.commence_time != lay.commence_time
        {
            return Err(Error::bad(
                "OddsPapi returned conflicting details for a fixture.",
            ));
        }
        back.bookmakers.extend(lay.bookmakers);
        matched.push(back);
    }
    Ok(matched)
}
