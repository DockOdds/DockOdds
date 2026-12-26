//! ============================================================================
//! Module:      crate::odds::providers::sharpapi
//! Purpose:     SharpAPI v1 client with usage checks and event normalization.
//! Details:     Authenticates via `X-API-Key`, verifies allowance against
//!              `/api/v1/account/usage`, fetches bounded pre-match decimal
//!              moneyline rows from `/api/v1/odds`, and groups flat back/lay
//!              rows into DockOdds `Event` snapshots with exchange liquidity.
//! ============================================================================

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use reqwest::{Client, Response};
use serde::Deserialize;

use crate::{
    odds::cache::{Event, Feed, Firm, Market, Outcome, Snapshot},
    server::Result,
};

use super::{Budget, check_response, unreachable};

const ORIGIN: &str = "https://api.sharpapi.io/api/v1";

#[derive(Deserialize)]
struct UsageEnvelope {
    data: UsageData,
}

#[derive(Deserialize)]
struct UsageData {
    rate_limit: Option<RateLimit>,
}

#[derive(Deserialize)]
struct RateLimit {
    remaining: Option<u32>,
}

#[derive(Deserialize)]
struct OddsEnvelope {
    #[serde(default)]
    data: Vec<SharpOddsRow>,
}

#[derive(Deserialize)]
struct SharpOddsRow {
    sportsbook: String,
    event_id: String,
    #[serde(default)]
    event_uuid: Option<String>,
    #[serde(default)]
    home_team: String,
    #[serde(default)]
    away_team: String,
    #[serde(default)]
    market_type: String,
    #[serde(default)]
    selection: String,
    #[serde(default)]
    selection_type: Option<String>,
    #[serde(default)]
    team_side: Option<String>,
    #[serde(default)]
    odds_decimal: Option<f64>,
    #[serde(default)]
    best_bid_liquidity: Option<f64>,
    #[serde(default)]
    deep_link: Option<String>,
    #[serde(default)]
    start_time: Option<DateTime<Utc>>,
    #[serde(default)]
    event_start_time: Option<DateTime<Utc>>,
    #[serde(default)]
    price_updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    timestamp: Option<DateTime<Utc>>,
    #[serde(default)]
    is_live: Option<bool>,
    #[serde(default)]
    is_active: Option<bool>,
    #[serde(default)]
    is_player_prop: Option<bool>,
}

/// Maps DockOdds league keys onto SharpAPI league slugs.
pub(crate) fn remote_league_key(league: &str) -> &str {
    match league {
        "soccer_epl" => "england_-_premier_league",
        "soccer_efl_champ" => "england_-_championship",
        "soccer_england_league1" => "england_-_league_one",
        "soccer_england_league2" => "england_-_league_two",
        "soccer_uefa_champs_league" => "uefa_-_champions_league",
        "soccer_uefa_europa_league" => "uefa_-_europa_league",
        "soccer_uefa_europa_conference_league" => "uefa_-_europa_conference_league",
        "soccer_spain_la_liga" => "spain_-_la_liga",
        "soccer_germany_bundesliga" => "germany_-_bundesliga",
        "basketball_nba" => "nba",
        "basketball_euroleague" => "euroleague",
        "americanfootball_nfl" => "nfl",
        "icehockey_nhl" => "nhl",
        "baseball_mlb" => "mlb",
        "mma_mixed_martial_arts" => "ufc",
        other => other,
    }
}

/// Fetches a single bounded page of pre-match decimal moneyline odds from SharpAPI v1.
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
            .get(format!("{ORIGIN}/account/usage"))
            .header("X-API-Key", key)
            .send()
            .await
            .map_err(unreachable)?;
        check_response(&response)?;
        let header_remaining = remaining_header(&response);
        let usage: UsageEnvelope = response.json().await.map_err(unreachable)?;
        let remaining = usage
            .data
            .rate_limit
            .and_then(|limit| limit.remaining)
            .or(header_remaining);
        budget.reconcile(remaining, None)?;
    }

    budget.reserve(1)?;
    let remote_league = remote_league_key(league);
    let books = format!("{},{}", feed.remote_back, feed.remote_lay);
    let mut query = vec![
        ("league", remote_league),
        ("sportsbook", books.as_str()),
        ("market", "moneyline,moneyline_3way"),
        ("is_live", "false"),
        ("is_player_prop", "false"),
        ("is_main_line", "true"),
        ("odds_format", "decimal"),
        ("limit", "200"),
    ];
    if limit_window && window_hours <= 168 {
        query.push(("date_range", "week"));
    }

    let response = client
        .get(format!("{ORIGIN}/odds"))
        .header("X-API-Key", key)
        .query(&query)
        .send()
        .await
        .map_err(unreachable)?;
    budget.reconcile(remaining_header(&response), None)?;
    check_response(&response)?;

    let payload: OddsEnvelope = response.json().await.map_err(unreachable)?;
    let events = normalize_rows(payload.data, feed);
    Ok(Snapshot {
        fetched_at: Utc::now(),
        events,
    })
}

struct EventBucket {
    home_team: String,
    away_team: String,
    from_back: bool,
    commence_time: DateTime<Utc>,
    back_outcomes: BTreeMap<String, Outcome>,
    lay_outcomes: BTreeMap<String, Outcome>,
    back_updated: Option<DateTime<Utc>>,
    lay_updated: Option<DateTime<Utc>>,
}

/// Groups flat SharpAPI `Odds` rows by canonical event ID into DockOdds `Event` snapshots.
fn normalize_rows(rows: Vec<SharpOddsRow>, feed: &Feed) -> Vec<Event> {
    let mut grouped: BTreeMap<String, EventBucket> = BTreeMap::new();

    for row in rows {
        if row.is_live == Some(true)
            || row.is_active == Some(false)
            || row.is_player_prop == Some(true)
            || !is_moneyline_market(&row.market_type)
        {
            continue;
        }
        let is_back = row.sportsbook.eq_ignore_ascii_case(&feed.remote_back);
        let is_lay = row.sportsbook.eq_ignore_ascii_case(feed.remote_lay);
        if !is_back && !is_lay {
            continue;
        }
        let Some(price) = row
            .odds_decimal
            .filter(|v| v.is_finite() && *v > 1.0 && *v <= 10_000.0)
        else {
            continue;
        };
        let Some(commence_time) = row.start_time.or(row.event_start_time) else {
            continue;
        };
        let event_key = row
            .event_uuid
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| row.event_id.trim());
        let home_team = row.home_team.trim();
        let away_team = row.away_team.trim();
        if event_key.is_empty() || home_team.is_empty() || away_team.is_empty() {
            continue;
        }

        let bucket = grouped
            .entry(event_key.to_owned())
            .or_insert_with(|| EventBucket {
                home_team: home_team.to_owned(),
                away_team: away_team.to_owned(),
                from_back: is_back,
                commence_time,
                back_outcomes: BTreeMap::new(),
                lay_outcomes: BTreeMap::new(),
                back_updated: None,
                lay_updated: None,
            });
        if is_back && !bucket.from_back {
            bucket.home_team = home_team.to_owned();
            bucket.away_team = away_team.to_owned();
            bucket.from_back = true;
        }

        let side_key = canonical_side(&row);
        let last_update = row.price_updated_at.or(row.timestamp);
        let bet_limit = if is_lay {
            row.best_bid_liquidity
                .filter(|size| size.is_finite() && *size >= 0.0)
        } else {
            None
        };
        let outcome = Outcome {
            name: side_key.clone(),
            price,
            last_update,
            bet_limit,
            link: row.deep_link.filter(|url| !url.trim().is_empty()),
        };

        if is_back {
            upsert_outcome(&mut bucket.back_outcomes, side_key, outcome);
            bucket.back_updated = newer_time(bucket.back_updated, last_update);
        } else {
            upsert_outcome(&mut bucket.lay_outcomes, side_key, outcome);
            bucket.lay_updated = newer_time(bucket.lay_updated, last_update);
        }
    }

    let mut events = Vec::with_capacity(grouped.len());
    for (id, bucket) in grouped {
        let mut bookmakers = Vec::with_capacity(2);
        if !bucket.back_outcomes.is_empty() {
            let outcomes = bucket
                .back_outcomes
                .into_values()
                .map(|mut item| {
                    item.name = resolve_side_label(&item.name, &bucket.home_team, &bucket.away_team);
                    item
                })
                .collect();
            bookmakers.push(Firm {
                key: feed.back.clone(),
                last_update: bucket.back_updated,
                markets: vec![Market {
                    key: "h2h".to_owned(),
                    last_update: bucket.back_updated,
                    outcomes,
                    link: None,
                }],
                link: None,
            });
        }
        if !bucket.lay_outcomes.is_empty() {
            let outcomes = bucket
                .lay_outcomes
                .into_values()
                .map(|mut item| {
                    item.name = resolve_side_label(&item.name, &bucket.home_team, &bucket.away_team);
                    item
                })
                .collect();
            bookmakers.push(Firm {
                key: feed.lay.to_owned(),
                last_update: bucket.lay_updated,
                markets: vec![Market {
                    key: "h2h_lay".to_owned(),
                    last_update: bucket.lay_updated,
                    outcomes,
                    link: None,
                }],
                link: None,
            });
        }
        if !bookmakers.is_empty() {
            events.push(Event {
                id,
                home_team: bucket.home_team,
                away_team: bucket.away_team,
                commence_time: bucket.commence_time,
                bookmakers,
            });
        }
    }
    events
}

fn is_moneyline_market(market_type: &str) -> bool {
    matches!(
        market_type.trim().to_ascii_lowercase().as_str(),
        "moneyline" | "moneyline_3way" | "moneyline_3_way" | "3_way_moneyline" | "h2h"
    )
}

fn canonical_side(row: &SharpOddsRow) -> String {
    let side = row
        .team_side
        .as_deref()
        .or(row.selection_type.as_deref())
        .map(str::trim);
    match side.map(str::to_ascii_lowercase).as_deref() {
        Some("home") => "__home__".to_owned(),
        Some("away") => "__away__".to_owned(),
        Some("draw" | "tie") => "__draw__".to_owned(),
        _ => row.selection.trim().to_owned(),
    }
}

fn resolve_side_label(key: &str, home_team: &str, away_team: &str) -> String {
    match key {
        "__home__" => home_team.to_owned(),
        "__away__" => away_team.to_owned(),
        "__draw__" => "Draw".to_owned(),
        other => other.to_owned(),
    }
}

fn upsert_outcome(map: &mut BTreeMap<String, Outcome>, key: String, incoming: Outcome) {
    let replace = match map.get(&key) {
        Some(existing) => match (existing.last_update, incoming.last_update) {
            (Some(old), Some(new)) => new >= old,
            (None, Some(_)) => true,
            _ => false,
        },
        None => true,
    };
    if replace {
        map.insert(key, incoming);
    }
}

fn newer_time(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}

fn remaining_header(response: &Response) -> Option<u32> {
    response
        .headers()
        .get("x-ratelimit-remaining")?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn maps_sharpapi_leagues_and_normalizes_back_lay_rows() {
        assert_eq!(remote_league_key("soccer_epl"), "england_-_premier_league");
        assert_eq!(remote_league_key("basketball_nba"), "nba");
        assert_eq!(remote_league_key("custom_league"), "custom_league");

        let now = Utc.with_ymd_and_hms(2026, 12, 26, 21, 0, 0).unwrap();
        let feed = Feed {
            key: "sharpapi/soccer_epl/bet365/smarkets".into(),
            back: "bet365".into(),
            lay: "smarkets".into(),
            remote_back: "bet365".into(),
            remote_lay: "smarkets_lay",
        };
        let rows = vec![
            SharpOddsRow {
                sportsbook: "bet365".into(),
                event_id: "ev-1".into(),
                event_uuid: Some("uuid-1".into()),
                home_team: "Arsenal".into(),
                away_team: "Chelsea".into(),
                market_type: "moneyline_3way".into(),
                selection: "Arsenal".into(),
                selection_type: Some("home".into()),
                team_side: Some("home".into()),
                odds_decimal: Some(2.15),
                best_bid_liquidity: None,
                deep_link: Some("https://www.bet365.com/ev/1".into()),
                start_time: Some(now + Duration::hours(4)),
                event_start_time: None,
                price_updated_at: Some(now),
                timestamp: Some(now),
                is_live: Some(false),
                is_active: Some(true),
                is_player_prop: Some(false),
            },
            SharpOddsRow {
                sportsbook: "smarkets_lay".into(),
                event_id: "ev-1-sm".into(),
                event_uuid: Some("uuid-1".into()),
                home_team: "Arsenal FC".into(),
                away_team: "Chelsea FC".into(),
                market_type: "moneyline_3way".into(),
                selection: "Arsenal FC".into(),
                selection_type: Some("home".into()),
                team_side: Some("home".into()),
                odds_decimal: Some(2.18),
                best_bid_liquidity: Some(310.0),
                deep_link: Some("https://smarkets.com/event/1".into()),
                start_time: Some(now + Duration::hours(4)),
                event_start_time: None,
                price_updated_at: Some(now),
                timestamp: Some(now),
                is_live: Some(false),
                is_active: Some(true),
                is_player_prop: Some(false),
            },
        ];

        let events = normalize_rows(rows, &feed);
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.id, "uuid-1");
        assert_eq!(event.home_team, "Arsenal");
        assert_eq!(event.away_team, "Chelsea");
        let back = event.bookmakers.iter().find(|f| f.key == "bet365").unwrap();
        let lay = event.bookmakers.iter().find(|f| f.key == "smarkets").unwrap();
        assert_eq!(back.markets[0].outcomes[0].name, "Arsenal");
        assert_eq!(back.markets[0].outcomes[0].price, 2.15);
        assert_eq!(lay.markets[0].key, "h2h_lay");
        assert_eq!(lay.markets[0].outcomes[0].name, "Arsenal");
        assert_eq!(lay.markets[0].outcomes[0].price, 2.18);
        assert_eq!(lay.markets[0].outcomes[0].bet_limit, Some(310.0));
    }
}
