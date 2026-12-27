//! ============================================================================
//! Module:      crate::odds::providers::propline
//! Purpose:     PropLine v1 client with daily quota reconciliation and lay depth.
//! Details:     Authenticates via `X-API-Key`, verifies quota via `/v1/sports`,
//!              requests `h2h` (or `race_winner` for racing sports) with
//!              `includeDepth=true` and `includeLinks=true`, converts American
//!              back and exchange `lay_price` quotes into decimal odds, and
//!              preserves exchange `lay_liquidity` depth.
//! ============================================================================

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use reqwest::{Client, Response};
use serde::Deserialize;

use crate::{
    odds::cache::{Event, Feed, Firm, Market, Outcome, Snapshot, is_racing_league},
    server::Result,
    settings::Exchange,
};

use super::{Budget, check_response, unreachable};

const ORIGIN: &str = "https://api.prop-line.com/v1";

#[derive(Deserialize)]
struct PropLineEvent {
    id: String,
    #[serde(default)]
    home_team: Option<String>,
    #[serde(default)]
    away_team: Option<String>,
    commence_time: Option<DateTime<Utc>>,
    #[serde(default)]
    last_update: Option<DateTime<Utc>>,
    #[serde(default)]
    bookmakers: Vec<PropLineFirm>,
}

#[derive(Deserialize)]
struct PropLineFirm {
    key: String,
    last_update: Option<DateTime<Utc>>,
    link: Option<String>,
    #[serde(default)]
    markets: Vec<PropLineMarket>,
}

#[derive(Deserialize)]
struct PropLineMarket {
    key: String,
    last_update: Option<DateTime<Utc>>,
    suspended_at: Option<DateTime<Utc>>,
    #[serde(default)]
    outcomes: Vec<PropLineOutcome>,
}

#[derive(Deserialize)]
struct PropLineOutcome {
    name: String,
    #[serde(default)]
    description: Option<String>,
    price: Option<i32>,
    price_decimal: Option<f64>,
    lay_price: Option<i32>,
    #[serde(default)]
    lay_price_decimal: Option<f64>,
    lay_liquidity: Option<f64>,
    book_updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    last_seen_at: Option<DateTime<Utc>>,
    side: Option<String>,
}

/// Converts integer American odds (`>= +100` or `<= -100`) to bounded decimal odds.
pub(crate) fn american_to_decimal(american: i32) -> Option<f64> {
    let raw = if american >= 100 {
        1.0 + f64::from(american) / 100.0
    } else if american <= -100 {
        1.0 + 100.0 / f64::from(american).abs()
    } else {
        return None;
    };
    let rounded = (raw * 10_000.0).round() / 10_000.0;
    (rounded.is_finite() && 1.0 < rounded && rounded <= 10_000.0).then_some(rounded)
}

/// Returns a conservative +1 Betfair Exchange tick lay estimate for a decimal back price
/// when PropLine's racing feed publishes best back prices without a separate `lay_price`.
pub(crate) fn betfair_next_tick(back: f64) -> Option<f64> {
    if !back.is_finite() || back <= 1.0 || back >= 1_000.0 {
        return None;
    }
    let tick = if back < 2.0 {
        0.01
    } else if back < 3.0 {
        0.02
    } else if back < 4.0 {
        0.05
    } else if back < 6.0 {
        0.10
    } else if back < 10.0 {
        0.20
    } else if back < 20.0 {
        0.50
    } else if back < 30.0 {
        1.00
    } else if back < 50.0 {
        2.00
    } else if back < 100.0 {
        5.00
    } else {
        10.00
    };
    let next = (((back + tick) * 100.0).round() / 100.0).min(1_000.0);
    (next.is_finite() && next > back && next <= 1_000.0).then_some(next)
}

/// Maps DockOdds / The-Odds-API league keys to canonical PropLine sport keys.
pub(crate) fn remote_league_key(league: &str) -> &str {
    match league {
        "soccer_efl_champ" => "soccer_championship",
        "soccer_uefa_champs_league" => "soccer_uefa_champions_league",
        "soccer_spain_la_liga" => "soccer_la_liga",
        "soccer_italy_serie_a" => "soccer_serie_a",
        "soccer_france_ligue_one" => "soccer_ligue_1",
        "soccer_spl" => "soccer_scottish_premiership",
        "soccer_belgium_first_div" => "soccer_belgium_pro_league",
        "soccer_portugal_primeira_liga" => "soccer_primeira_liga",
        "soccer_australia_aleague" => "soccer_a_league",
        "americanfootball_nfl" => "football_nfl",
        "americanfootball_ncaaf" => "football_ncaaf",
        "icehockey_nhl" => "hockey_nhl",
        "mma_mixed_martial_arts" => "mma_ufc",
        "boxing_boxing" => "boxing",
        "horse_racing_uk" => "horse_racing",
        "rugbyunion_six_nations" => "rugby_union",
        "cricket_international_t20" | "cricket_odi" | "cricket_test_match" => "cricket",
        "tennis_atp_wimbledon" | "tennis_wta_wimbledon" => "tennis",
        "golf_masters_tournament_winner" => "golf",
        other => other,
    }
}

/// Returns the PropLine v1 market key for `remote_league` (`race_winner` for racing, `h2h` otherwise).
pub(crate) fn remote_market_key(remote_league: &str) -> &'static str {
    if is_racing_league(remote_league) {
        "race_winner"
    } else {
        "h2h"
    }
}

/// Checks and reconciles daily PropLine quota via `/v1/sports` at most once every 6 hours.
pub async fn ensure_quota_checked(client: &Client, key: &str, budget: &Budget<'_>) -> Result<()> {
    if budget
        .read()?
        .checked_at
        .is_none_or(|at| at <= Utc::now() - Duration::hours(6))
    {
        let response = client
            .get(format!("{ORIGIN}/sports"))
            .header("X-API-Key", key)
            .send()
            .await
            .map_err(unreachable)?;
        check_response(&response)?;
        let (remaining, daily_used) = daily_quota_headers(&response);
        budget.reconcile_daily(remaining, daily_used)?;
    }
    Ok(())
}

/// Fetches fresh odds for all requested bookmakers and exchanges in one PropLine call per league,
/// returning `(cache_key, Snapshot)` pairs ready to write to SQLite on success.
pub async fn fetch_batch(
    client: &Client,
    league: &str,
    back_keys: &[String],
    exchanges: &[(Exchange, &'static str)],
    key: &str,
    budget: &Budget<'_>,
) -> Result<Vec<(String, Snapshot)>> {
    budget.reserve(1)?;
    let remote_league = remote_league_key(league);
    let remote_market = remote_market_key(remote_league);

    let mut venues = Vec::with_capacity(back_keys.len().saturating_add(exchanges.len()));
    let mut seen = HashSet::new();
    for back in back_keys {
        if !back.is_empty() && seen.insert(back.as_str()) {
            venues.push(back.as_str());
        }
    }
    for &(_, remote_lay) in exchanges {
        if !remote_lay.is_empty() && seen.insert(remote_lay) {
            venues.push(remote_lay);
        }
    }
    let venues_param = venues.join(",");

    let response = client
        .get(format!("{ORIGIN}/sports/{remote_league}/odds"))
        .header("X-API-Key", key)
        .query(&[
            ("bookmakers", venues_param.as_str()),
            ("markets", remote_market),
            ("includeDepth", "true"),
            ("includeLinks", "true"),
        ])
        .send()
        .await
        .map_err(unreachable)?;
    let (remaining, daily_used) = daily_quota_headers(&response);
    budget.reconcile_daily(remaining, daily_used)?;
    let fetched_at = Utc::now();
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let mut empty = Vec::with_capacity(back_keys.len().saturating_mul(exchanges.len()));
        for back in back_keys {
            for &(exchange, _) in exchanges {
                empty.push((
                    format!("propline/{league}/{back}/{}", exchange.key()),
                    Snapshot {
                        fetched_at,
                        events: Vec::new(),
                    },
                ));
            }
        }
        return Ok(empty);
    }
    check_response(&response)?;

    let raw_events: Vec<PropLineEvent> = response.json().await.map_err(unreachable)?;
    Ok(normalize_batch(
        raw_events,
        league,
        back_keys,
        exchanges,
        remote_market,
        fetched_at,
    ))
}

/// Fetches fresh back and exchange lay odds (with liquidity depth) from PropLine v1 for one feed.
pub async fn fetch(
    client: &Client,
    league: &str,
    feed: &Feed,
    key: &str,
    budget: &Budget<'_>,
) -> Result<Snapshot> {
    ensure_quota_checked(client, key, budget).await?;
    let exchange = match feed.lay {
        "betfair_ex_uk" => Exchange::BetfairExUk,
        "matchbook" => Exchange::Matchbook,
        _ => Exchange::Smarkets,
    };
    let mut batch = fetch_batch(
        client,
        league,
        std::slice::from_ref(&feed.remote_back),
        &[(exchange, feed.remote_lay)],
        key,
        budget,
    )
    .await?;
    Ok(batch
        .pop()
        .map(|(_, snapshot)| snapshot)
        .unwrap_or(Snapshot {
            fetched_at: Utc::now(),
            events: Vec::new(),
        }))
}

/// Fans out one PropLine league response into per-`(bookmaker, exchange)` cache snapshots
/// while building each venue's normalized `Firm` at most once per event.
fn normalize_batch(
    raw_events: Vec<PropLineEvent>,
    league: &str,
    back_keys: &[String],
    exchanges: &[(Exchange, &'static str)],
    remote_market: &str,
    fetched_at: DateTime<Utc>,
) -> Vec<(String, Snapshot)> {
    let allow_single_label = remote_market == "race_winner";
    let back_set: HashSet<&str> = back_keys.iter().map(String::as_str).collect();
    let lay_map: HashMap<&str, Exchange> = exchanges
        .iter()
        .map(|&(exchange, remote)| (remote, exchange))
        .collect();

    let pair_count = back_keys.len().saturating_mul(exchanges.len());
    let mut per_pair: HashMap<(String, &'static str), Vec<Event>> =
        HashMap::with_capacity(pair_count);
    for back in back_keys {
        for &(exchange, _) in exchanges {
            per_pair.insert((back.clone(), exchange.key()), Vec::new());
        }
    }

    for raw in raw_events {
        let home_team = raw.home_team.as_deref().unwrap_or("").trim().to_owned();
        let away_team = raw.away_team.as_deref().unwrap_or("").trim().to_owned();
        let Some(commence_time) = raw.commence_time else {
            continue;
        };
        if raw.id.is_empty()
            || home_team.is_empty()
            || (!allow_single_label && away_team.is_empty())
        {
            continue;
        }

        let mut backs: HashMap<String, Firm> = HashMap::new();
        let mut lays: HashMap<&'static str, Firm> = HashMap::new();
        for firm in raw.bookmakers {
            if back_set.contains(firm.key.as_str())
                && !backs.contains_key(&firm.key)
                && let Some(built) = build_back_firm(
                    &firm,
                    &firm.key,
                    &home_team,
                    &away_team,
                    remote_market,
                    raw.last_update,
                )
            {
                backs.insert(firm.key.clone(), built);
            }
            if let Some(&exchange) = lay_map.get(firm.key.as_str())
                && !lays.contains_key(exchange.key())
                && let Some(built) = build_lay_firm(
                    &firm,
                    exchange.key(),
                    &home_team,
                    &away_team,
                    remote_market,
                    raw.last_update,
                )
            {
                lays.insert(exchange.key(), built);
            }
        }
        if backs.is_empty() && lays.is_empty() {
            continue;
        }

        for back_key in back_keys {
            let back_firm = backs.get(back_key);
            for &(exchange, _) in exchanges {
                let lay_key = exchange.key();
                let lay_firm = lays.get(lay_key);
                if back_firm.is_none() && lay_firm.is_none() {
                    continue;
                }
                let mut bookmakers = Vec::with_capacity(2);
                if let Some(b) = back_firm {
                    bookmakers.push(b.clone());
                }
                if let Some(l) = lay_firm {
                    bookmakers.push(l.clone());
                }
                if let Some(events) = per_pair.get_mut(&(back_key.clone(), lay_key)) {
                    events.push(Event {
                        id: raw.id.clone(),
                        home_team: home_team.clone(),
                        away_team: away_team.clone(),
                        commence_time,
                        bookmakers,
                    });
                }
            }
        }
    }

    let cache_league = if is_racing_league(league) {
        remote_league_key(league)
    } else {
        league
    };
    let mut out = Vec::with_capacity(pair_count);
    for back_key in back_keys {
        for &(exchange, _) in exchanges {
            let lay_key = exchange.key();
            let events = per_pair
                .remove(&(back_key.clone(), lay_key))
                .unwrap_or_default();
            out.push((
                format!("propline/{cache_league}/{back_key}/{lay_key}"),
                Snapshot { fetched_at, events },
            ));
        }
    }
    out
}

/// Normalizes PropLine events into DockOdds snapshots with decimal `h2h` and `h2h_lay` markets.
#[cfg(test)]
fn normalize_events(
    raw_events: Vec<PropLineEvent>,
    feed: &Feed,
    remote_market: &str,
) -> Vec<Event> {
    let allow_single_label = remote_market == "race_winner";
    let mut events = Vec::with_capacity(raw_events.len());
    for raw in raw_events {
        let home_team = raw.home_team.as_deref().unwrap_or("").trim().to_owned();
        let away_team = raw.away_team.as_deref().unwrap_or("").trim().to_owned();
        let Some(commence_time) = raw.commence_time else {
            continue;
        };
        if raw.id.is_empty()
            || home_team.is_empty()
            || (!allow_single_label && away_team.is_empty())
        {
            continue;
        }

        let mut bookmakers = Vec::with_capacity(2);
        for firm in raw.bookmakers {
            if firm.key == feed.remote_back
                && let Some(back) = build_back_firm(
                    &firm,
                    &feed.back,
                    &home_team,
                    &away_team,
                    remote_market,
                    raw.last_update,
                )
            {
                bookmakers.push(back);
            }
            if firm.key == feed.remote_lay
                && let Some(lay) = build_lay_firm(
                    &firm,
                    feed.lay,
                    &home_team,
                    &away_team,
                    remote_market,
                    raw.last_update,
                )
            {
                bookmakers.push(lay);
            }
        }
        if !bookmakers.is_empty() {
            events.push(Event {
                id: raw.id,
                home_team,
                away_team,
                commence_time,
                bookmakers,
            });
        }
    }
    events
}

fn outcome_name(outcome: &PropLineOutcome, home_team: &str, away_team: &str) -> String {
    match outcome.side.as_deref() {
        Some("home") => home_team.to_owned(),
        Some("away") => away_team.to_owned(),
        Some("draw") => "Draw".to_owned(),
        _ => {
            let primary = outcome.name.trim();
            let desc = outcome.description.as_deref().map(str::trim).unwrap_or("");
            if !desc.is_empty()
                && (primary.is_empty()
                    || primary.eq_ignore_ascii_case("win")
                    || primary.eq_ignore_ascii_case("winner")
                    || primary.eq_ignore_ascii_case("yes"))
            {
                desc.to_owned()
            } else {
                primary.to_owned()
            }
        }
    }
}

/// Picks the freshest provider-reported verification timestamp so unchanged odds
/// confirmed on a recent market/firm scrape are not falsely marked as expired.
fn freshest_update(
    book_updated_at: Option<DateTime<Utc>>,
    last_seen_at: Option<DateTime<Utc>>,
    market_updated_at: Option<DateTime<Utc>>,
    firm_updated_at: Option<DateTime<Utc>>,
    event_updated_at: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    [
        book_updated_at,
        last_seen_at,
        market_updated_at,
        firm_updated_at,
        event_updated_at,
    ]
    .into_iter()
    .flatten()
    .max()
}

fn build_back_firm(
    firm: &PropLineFirm,
    mapped_key: &str,
    home_team: &str,
    away_team: &str,
    remote_market: &str,
    event_updated_at: Option<DateTime<Utc>>,
) -> Option<Firm> {
    let market = firm
        .markets
        .iter()
        .find(|market| market.key == remote_market && market.suspended_at.is_none())?;
    let mut outcomes = Vec::with_capacity(market.outcomes.len());
    for item in &market.outcomes {
        let price = item
            .price_decimal
            .filter(|v| v.is_finite() && *v > 1.0 && *v <= 10_000.0)
            .or_else(|| item.price.and_then(american_to_decimal));
        let Some(price) = price else {
            continue;
        };
        let name = outcome_name(item, home_team, away_team);
        if name.is_empty() {
            continue;
        }
        outcomes.push(Outcome {
            name,
            price,
            last_update: freshest_update(
                item.book_updated_at,
                item.last_seen_at,
                market.last_update,
                firm.last_update,
                event_updated_at,
            ),
            bet_limit: None,
            link: None,
        });
    }
    if outcomes.is_empty() {
        return None;
    }
    Some(Firm {
        key: mapped_key.to_owned(),
        last_update: firm.last_update.or(market.last_update).or(event_updated_at),
        markets: vec![Market {
            key: "h2h".to_owned(),
            last_update: market.last_update.or(firm.last_update).or(event_updated_at),
            outcomes,
            link: None,
        }],
        link: firm.link.clone(),
    })
}

fn build_lay_firm(
    firm: &PropLineFirm,
    lay_key: &str,
    home_team: &str,
    away_team: &str,
    remote_market: &str,
    event_updated_at: Option<DateTime<Utc>>,
) -> Option<Firm> {
    let market = firm
        .markets
        .iter()
        .find(|market| market.key == remote_market && market.suspended_at.is_none())?;
    let allow_racing_tick_fallback =
        remote_market == "race_winner" && firm.key == crate::odds::cache::PROPLINE_RACING_REFERENCE;
    let mut outcomes = Vec::with_capacity(market.outcomes.len());
    for item in &market.outcomes {
        let explicit_lay = item
            .lay_price_decimal
            .filter(|v| v.is_finite() && *v > 1.0 && *v <= 10_000.0)
            .or_else(|| item.lay_price.and_then(american_to_decimal));
        let (price, bet_limit) = if let Some(lay_price) = explicit_lay {
            (
                lay_price,
                item.lay_liquidity
                    .filter(|size| size.is_finite() && *size >= 0.0),
            )
        } else if allow_racing_tick_fallback {
            let Some(back_price) = item
                .price_decimal
                .filter(|v| v.is_finite() && *v > 1.0 && *v <= 10_000.0)
                .or_else(|| item.price.and_then(american_to_decimal))
            else {
                continue;
            };
            let Some(est_lay) = betfair_next_tick(back_price) else {
                continue;
            };
            // Leave liquidity unknown (`None`) so rank.rs marks the row `check_liquidity`.
            (est_lay, None)
        } else {
            continue;
        };
        let name = outcome_name(item, home_team, away_team);
        if name.is_empty() {
            continue;
        }
        outcomes.push(Outcome {
            name,
            price,
            last_update: freshest_update(
                item.book_updated_at,
                item.last_seen_at,
                market.last_update,
                firm.last_update,
                event_updated_at,
            ),
            bet_limit,
            link: None,
        });
    }
    if outcomes.is_empty() {
        return None;
    }
    Some(Firm {
        key: lay_key.to_owned(),
        last_update: firm.last_update.or(market.last_update).or(event_updated_at),
        markets: vec![Market {
            key: "h2h_lay".to_owned(),
            last_update: market.last_update.or(firm.last_update).or(event_updated_at),
            outcomes,
            link: None,
        }],
        link: firm.link.clone(),
    })
}

fn header_u32(response: &Response, name: &str) -> Option<u32> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn daily_quota_headers(response: &Response) -> (Option<u32>, Option<u32>) {
    let limit = header_u32(response, "x-daily-limit");
    let used = header_u32(response, "x-daily-used");
    let remaining = header_u32(response, "x-daily-remaining")
        .or_else(|| limit.zip(used).map(|(cap, spent)| cap.saturating_sub(spent)))
        .or_else(|| header_u32(response, "x-requests-remaining"))
        .or_else(|| header_u32(response, "ratelimit-remaining"));
    let inferred_used = used.or_else(|| {
        limit
            .zip(remaining)
            .map(|(cap, left)| cap.saturating_sub(left))
    });
    (remaining, inferred_used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn converts_american_odds_to_decimal_safely() {
        assert_eq!(american_to_decimal(100), Some(2.0));
        assert_eq!(american_to_decimal(150), Some(2.5));
        assert_eq!(american_to_decimal(-100), Some(2.0));
        assert_eq!(american_to_decimal(-200), Some(1.5));
        assert_eq!(american_to_decimal(0), None);
        assert_eq!(american_to_decimal(99), None);
        assert_eq!(american_to_decimal(-99), None);
    }

    #[test]
    fn normalizes_back_and_exchange_lay_depth_with_side_alignment() {
        let now = Utc.with_ymd_and_hms(2026, 12, 26, 21, 0, 0).unwrap();
        let feed = Feed {
            key: "propline/soccer_epl/bet365/smarkets".into(),
            back: "bet365".into(),
            lay: "smarkets".into(),
            remote_back: "bet365".into(),
            remote_lay: "smarkets".into(),
        };
        let raw = vec![PropLineEvent {
            id: "pl-evt-1".into(),
            home_team: Some("Arsenal".into()),
            away_team: Some("Chelsea".into()),
            commence_time: Some(now + Duration::hours(5)),
            last_update: Some(now),
            bookmakers: vec![
                PropLineFirm {
                    key: "bet365".into(),
                    last_update: Some(now),
                    link: Some("https://www.bet365.com/event/1".into()),
                    markets: vec![PropLineMarket {
                        key: "h2h".into(),
                        last_update: Some(now),
                        suspended_at: None,
                        outcomes: vec![
                            PropLineOutcome {
                                name: "Arsenal FC".into(),
                                description: None,
                                price: Some(110),
                                price_decimal: None,
                                lay_price: None,
                                lay_price_decimal: None,
                                lay_liquidity: None,
                                book_updated_at: Some(now),
                                last_seen_at: None,
                                side: Some("home".into()),
                            },
                            PropLineOutcome {
                                name: "Draw".into(),
                                description: None,
                                price: Some(250),
                                price_decimal: None,
                                lay_price: None,
                                lay_price_decimal: None,
                                lay_liquidity: None,
                                book_updated_at: Some(now),
                                last_seen_at: None,
                                side: Some("draw".into()),
                            },
                        ],
                    }],
                },
                PropLineFirm {
                    key: "smarkets".into(),
                    last_update: Some(now),
                    link: Some("https://smarkets.com/event/123".into()),
                    markets: vec![PropLineMarket {
                        key: "h2h".into(),
                        last_update: Some(now),
                        suspended_at: None,
                        outcomes: vec![
                            PropLineOutcome {
                                name: "Arsenal".into(),
                                description: None,
                                price: Some(108),
                                price_decimal: None,
                                lay_price: Some(112),
                                lay_price_decimal: None,
                                lay_liquidity: Some(245.5),
                                book_updated_at: Some(now),
                                last_seen_at: None,
                                side: Some("home".into()),
                            },
                            PropLineOutcome {
                                name: "Draw".into(),
                                description: None,
                                price: Some(245),
                                price_decimal: None,
                                lay_price: Some(260),
                                lay_price_decimal: None,
                                lay_liquidity: Some(120.0),
                                book_updated_at: Some(now),
                                last_seen_at: None,
                                side: Some("draw".into()),
                            },
                        ],
                    }],
                },
            ],
        }];

        let normalized = normalize_events(raw, &feed, "h2h");
        assert_eq!(normalized.len(), 1);
        let event = &normalized[0];
        assert_eq!(event.bookmakers.len(), 2);

        let back = event.bookmakers.iter().find(|f| f.key == "bet365").unwrap();
        assert_eq!(back.markets[0].key, "h2h");
        assert_eq!(back.markets[0].outcomes[0].name, "Arsenal");
        assert_eq!(back.markets[0].outcomes[0].price, 2.1);

        let lay = event.bookmakers.iter().find(|f| f.key == "smarkets").unwrap();
        assert_eq!(lay.markets[0].key, "h2h_lay");
        assert_eq!(lay.markets[0].outcomes[0].name, "Arsenal");
        assert_eq!(lay.markets[0].outcomes[0].price, 2.12);
        assert_eq!(lay.markets[0].outcomes[0].bet_limit, Some(245.5));
    }

    #[test]
    fn normalizes_horse_racing_race_winner_with_empty_away_team() {
        assert_eq!(remote_market_key("horse_racing"), "race_winner");
        assert_eq!(remote_market_key("soccer_epl"), "h2h");

        let now = Utc.with_ymd_and_hms(2026, 12, 27, 8, 0, 0).unwrap();
        let feed = Feed {
            key: "propline/horse_racing/tab_au/betfair_ex_uk".into(),
            back: "tab_au".into(),
            lay: "betfair_ex_uk",
            remote_back: "tab_au".into(),
            remote_lay: "betfair_ex",
        };
        let payload = serde_json::json!([
            {
                "id": "pl-race-7",
                "home_team": "Flemington R7",
                "away_team": null,
                "commence_time": (now + Duration::hours(2)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "tab_au",
                        "last_update": now.to_rfc3339(),
                        "markets": [
                            {
                                "key": "race_winner",
                                "last_update": now.to_rfc3339(),
                                "outcomes": [
                                    { "name": "1. Pride Of Jenni", "price": 350 },
                                    { "name": "2. Mr Brightside", "price": 220 }
                                ]
                            }
                        ]
                    },
                    {
                        "key": "betfair_ex",
                        "last_update": now.to_rfc3339(),
                        "markets": [
                            {
                                "key": "race_winner",
                                "last_update": now.to_rfc3339(),
                                "outcomes": [
                                    {
                                        "name": "Pride Of Jenni",
                                        "price": 340,
                                        "lay_price": 360,
                                        "lay_liquidity": 180.0
                                    },
                                    {
                                        "name": "Mr Brightside",
                                        "price": 215,
                                        "lay_price": 230,
                                        "lay_liquidity": 420.5
                                    }
                                ]
                            }
                        ]
                    }
                ]
            }
        ]);
        let raw: Vec<PropLineEvent> = serde_json::from_value(payload).unwrap();
        let normalized = normalize_events(raw, &feed, remote_market_key("horse_racing"));
        assert_eq!(normalized.len(), 1);
        let race = &normalized[0];
        assert_eq!(race.home_team, "Flemington R7");
        assert_eq!(race.away_team, "");
        assert_eq!(race.bookmakers.len(), 2);

        let back = race.bookmakers.iter().find(|f| f.key == "tab_au").unwrap();
        assert_eq!(back.markets[0].key, "h2h");
        assert_eq!(back.markets[0].outcomes[0].name, "1. Pride Of Jenni");
        assert_eq!(back.markets[0].outcomes[0].price, 4.5);

        let lay = race
            .bookmakers
            .iter()
            .find(|f| f.key == "betfair_ex_uk")
            .unwrap();
        assert_eq!(lay.markets[0].key, "h2h_lay");
        assert_eq!(lay.markets[0].outcomes[0].name, "Pride Of Jenni");
        assert_eq!(lay.markets[0].outcomes[0].price, 4.6);
        assert_eq!(lay.markets[0].outcomes[0].bet_limit, Some(180.0));
    }

    #[test]
    fn normalize_batch_fans_out_multiple_bookmakers_and_exchanges_from_one_response() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 16, 0, 0).unwrap();
        let older = now - Duration::hours(10);
        let payload = serde_json::json!([
            {
                "id": "pl-batch-1",
                "home_team": "Arsenal",
                "away_team": "Chelsea",
                "commence_time": (now + Duration::hours(6)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "bet365",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Arsenal", "price": 110, "side": "home", "book_updated_at": older.to_rfc3339() }
                            ]
                        }]
                    },
                    {
                        "key": "coral",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Arsenal", "price": 105, "side": "home", "book_updated_at": now.to_rfc3339() }
                            ]
                        }]
                    },
                    {
                        "key": "smarkets",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Arsenal", "price": 108, "lay_price": 112, "lay_liquidity": 250.0, "side": "home", "book_updated_at": now.to_rfc3339() }
                            ]
                        }]
                    },
                    {
                        "key": "betfair_ex",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Arsenal", "price": 109, "lay_price": 114, "lay_liquidity": 500.0, "side": "home", "book_updated_at": now.to_rfc3339() }
                            ]
                        }]
                    }
                ]
            }
        ]);
        let raw: Vec<PropLineEvent> = serde_json::from_value(payload).unwrap();
        let batch = normalize_batch(
            raw,
            "soccer_epl",
            &["bet365".into(), "coral".into()],
            &[(Exchange::Smarkets, "smarkets"), (Exchange::BetfairExUk, "betfair_ex")],
            "h2h",
            now,
        );
        assert_eq!(batch.len(), 4);
        let map: HashMap<String, Snapshot> = batch.into_iter().collect();

        let b365_sm = &map["propline/soccer_epl/bet365/smarkets"];
        assert_eq!(b365_sm.events.len(), 1);
        assert_eq!(b365_sm.events[0].bookmakers.len(), 2);
        // Freshest verification timestamp (now) beats older book_updated_at.
        assert_eq!(
            b365_sm.events[0].bookmakers[0].markets[0].outcomes[0].last_update,
            Some(now)
        );

        let coral_bf = &map["propline/soccer_epl/coral/betfair_ex_uk"];
        assert_eq!(coral_bf.events.len(), 1);
        let bf_lay = coral_bf.events[0]
            .bookmakers
            .iter()
            .find(|f| f.key == "betfair_ex_uk")
            .unwrap();
        assert_eq!(bf_lay.markets[0].outcomes[0].price, 2.14);
        assert_eq!(bf_lay.markets[0].outcomes[0].bet_limit, Some(500.0));
    }

    #[test]
    fn normalize_batch_builds_betfair_exchange_racing_reference_back_and_lay_snapshot() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 13, 0, 0).unwrap();
        let payload = serde_json::json!([
            {
                "id": "pl-uk-race-1",
                "home_team": "Kempton 14:30",
                "away_team": "",
                "commence_time": (now + Duration::hours(2)).to_rfc3339(),
                "last_update": now.to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "betfair_ex",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "race_winner",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                {
                                    "name": "Win",
                                    "description": "Galopin Des Champs",
                                    "price": 240,
                                    "lay_price": 245,
                                    "lay_liquidity": 620.0,
                                    "last_seen_at": now.to_rfc3339()
                                },
                                {
                                    "name": "Banbridge",
                                    "price": 450,
                                    "lay_price": 470,
                                    "lay_liquidity": 310.0,
                                    "last_seen_at": now.to_rfc3339()
                                }
                            ]
                        }]
                    }
                ]
            }
        ]);
        let raw: Vec<PropLineEvent> = serde_json::from_value(payload).unwrap();
        let batch = normalize_batch(
            raw,
            "horse_racing",
            &["betfair_ex".into()],
            &[(Exchange::BetfairExUk, "betfair_ex")],
            "race_winner",
            now,
        );
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].0, "propline/horse_racing/betfair_ex/betfair_ex_uk");
        let events = &batch[0].1.events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].bookmakers.len(), 2);

        let back = events[0].bookmakers.iter().find(|f| f.key == "betfair_ex").unwrap();
        assert_eq!(back.markets[0].key, "h2h");
        assert_eq!(back.markets[0].outcomes[0].name, "Galopin Des Champs");
        assert_eq!(back.markets[0].outcomes[0].price, 3.4);
        assert_eq!(back.markets[0].outcomes[1].name, "Banbridge");
        assert_eq!(back.markets[0].outcomes[1].price, 5.5);

        let lay = events[0].bookmakers.iter().find(|f| f.key == "betfair_ex_uk").unwrap();
        assert_eq!(lay.markets[0].key, "h2h_lay");
        assert_eq!(lay.markets[0].outcomes[0].name, "Galopin Des Champs");
        assert_eq!(lay.markets[0].outcomes[0].price, 3.45);
        assert_eq!(lay.markets[0].outcomes[0].bet_limit, Some(620.0));
    }

    #[test]
    fn freshest_update_prefers_recent_market_verification_over_older_price_change() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 9, 0, 0).unwrap();
        let older = now - Duration::hours(12);
        assert_eq!(
            freshest_update(Some(older), None, Some(now), Some(older), None),
            Some(now)
        );
        assert_eq!(
            freshest_update(Some(older), Some(now), None, None, None),
            Some(now)
        );
        assert_eq!(
            freshest_update(Some(older), None, None, Some(now), None),
            Some(now)
        );
        assert_eq!(
            freshest_update(Some(older), None, None, None, Some(now)),
            Some(now)
        );
        assert_eq!(
            freshest_update(Some(older), None, None, None, None),
            Some(older)
        );
        assert_eq!(freshest_update(None, None, None, None, None), None);
    }

    #[test]
    fn betfair_next_tick_follows_official_ladder_and_bounds() {
        assert_eq!(betfair_next_tick(1.4608), Some(1.47));
        assert_eq!(betfair_next_tick(2.28), Some(2.30));
        assert_eq!(betfair_next_tick(3.75), Some(3.80));
        assert_eq!(betfair_next_tick(5.0), Some(5.10));
        assert_eq!(betfair_next_tick(8.0), Some(8.20));
        assert_eq!(betfair_next_tick(16.0), Some(16.50));
        assert_eq!(betfair_next_tick(25.0), Some(26.0));
        assert_eq!(betfair_next_tick(40.0), Some(42.0));
        assert_eq!(betfair_next_tick(60.0), Some(65.0));
        assert_eq!(betfair_next_tick(120.0), Some(130.0));
        assert_eq!(betfair_next_tick(999.0), Some(1_000.0));
        assert_eq!(betfair_next_tick(1.0), None);
        assert_eq!(betfair_next_tick(1_000.0), None);
        assert_eq!(betfair_next_tick(f64::NAN), None);
    }

    #[test]
    fn normalize_batch_estimates_betfair_racing_lay_tick_only_when_lay_price_absent() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 23, 40, 0).unwrap();
        let racing_payload = serde_json::json!([
            {
                "id": "1116775",
                "home_team": "Chepstow R2",
                "away_team": "",
                "commence_time": (now + Duration::hours(12)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "betfair_ex",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "race_winner",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Silver Arrow", "price": 275 },
                                { "name": "Always Be Vicki", "price": -217 }
                            ]
                        }]
                    }
                ]
            }
        ]);
        let raw: Vec<PropLineEvent> = serde_json::from_value(racing_payload).unwrap();
        let batch = normalize_batch(
            raw,
            "horse_racing",
            &["betfair_ex".into()],
            &[(Exchange::BetfairExUk, "betfair_ex")],
            "race_winner",
            now,
        );
        let events = &batch[0].1.events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].bookmakers.len(), 2);

        let back = events[0].bookmakers.iter().find(|f| f.key == "betfair_ex").unwrap();
        assert_eq!(back.markets[0].outcomes[0].price, 3.75);
        assert_eq!(back.markets[0].outcomes[1].price, 1.4608);

        let lay = events[0].bookmakers.iter().find(|f| f.key == "betfair_ex_uk").unwrap();
        assert_eq!(lay.markets[0].key, "h2h_lay");
        assert_eq!(lay.markets[0].outcomes[0].name, "Silver Arrow");
        assert_eq!(lay.markets[0].outcomes[0].price, 3.80);
        assert_eq!(lay.markets[0].outcomes[0].bet_limit, None);
        assert_eq!(lay.markets[0].outcomes[1].name, "Always Be Vicki");
        assert_eq!(lay.markets[0].outcomes[1].price, 1.47);
        assert_eq!(lay.markets[0].outcomes[1].bet_limit, None);

        // Non-racing markets must never synthesize lay prices when `lay_price` is omitted.
        let soccer_payload = serde_json::json!([
            {
                "id": "epl-no-lay",
                "home_team": "Arsenal",
                "away_team": "Chelsea",
                "commence_time": (now + Duration::hours(12)).to_rfc3339(),
                "bookmakers": [
                    {
                        "key": "betfair_ex",
                        "last_update": now.to_rfc3339(),
                        "markets": [{
                            "key": "h2h",
                            "last_update": now.to_rfc3339(),
                            "outcomes": [
                                { "name": "Arsenal", "price": 150, "side": "home" },
                                { "name": "Chelsea", "price": 200, "side": "away" }
                            ]
                        }]
                    }
                ]
            }
        ]);
        let soccer_raw: Vec<PropLineEvent> = serde_json::from_value(soccer_payload).unwrap();
        let soccer_batch = normalize_batch(
            soccer_raw,
            "soccer_epl",
            &["betfair_ex".into()],
            &[(Exchange::BetfairExUk, "betfair_ex")],
            "h2h",
            now,
        );
        assert_eq!(soccer_batch[0].1.events.len(), 1);
        assert_eq!(soccer_batch[0].1.events[0].bookmakers.len(), 1);
        assert_eq!(soccer_batch[0].1.events[0].bookmakers[0].key, "betfair_ex");
    }
}
