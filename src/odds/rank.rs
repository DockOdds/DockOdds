//! ============================================================================
//! Module:      crate::odds::rank
//! Purpose:     Fixture eligibility filtering, quote freshness checks, and ranking.
//! Details:     Evaluates cached back/lay selections against stake, odds, and
//!              liquidity constraints, flags quote issues, and ranks ready
//!              matches by highest expected pence first.
//! ============================================================================

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Europe::London;
use serde::Serialize;

use crate::{
    calculator::{Calculation, Mode, Prices, calculate},
    ledger::Fixture,
};

use super::{
    Search,
    cache::{Event, Feed, Firm, Market, Outcome, Saved},
    links::{self, MatchLinks},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Expired,
    CheckLiquidity,
    Unverified,
}

#[derive(Serialize)]
pub struct Match {
    pub fixture: Fixture,
    pub event: String,
    pub selection: String,
    pub status: Status,
    pub available: Option<f64>,
    pub prices: Option<Prices>,
    pub result: Option<Calculation>,
    pub odds_diff: Option<f64>,
    pub links: MatchLinks,
}

/// Ranks eligible selections from a saved league snapshot against `search` filters.
pub fn rank_for_league(
    saved: &Saved,
    search: &Search,
    league: &str,
    feed: &Feed,
    now: DateTime<Utc>,
) -> Vec<Match> {
    let mut matches: Vec<_> = saved
        .snapshot
        .events
        .iter()
        .filter(|event| eligible(event, search, now))
        .flat_map(|event| matches_for_event(event, league, feed, search, saved, now))
        .collect();
    sort_and_limit(&mut matches, search.mode, usize::from(search.settings.max_matches));
    matches
}

/// Returns `true` when the match carries live, unexpired quotes (with or without reported depth).
fn is_fresh(status: Status) -> bool {
    matches!(status, Status::Ready | Status::CheckLiquidity)
}

/// Converts the absolute back-vs-lay decimal odds difference into deterministic integer units (1e-4).
fn odds_gap_units(item: &Match) -> u64 {
    let Some(prices) = item.prices else {
        return u64::MAX;
    };
    let diff = (prices.lay - prices.back).abs();
    if !diff.is_finite() {
        return u64::MAX;
    }
    // MISRA-DEVIATION(DOCK-04): value is finite and clamped to [0.0, 1e12] before u64 cast.
    ((diff * 10_000.0).round().clamp(0.0, 1_000_000_000_000.0)) as u64
}

/// Sorts candidate matches by closeness (qualifying) or expected value (free bet) and caps at `limit`.
pub fn sort_and_limit(matches: &mut Vec<Match>, mode: Mode, limit: usize) {
    matches.sort_by(|a, b| {
        let fresh_rank = |item: &Match| u8::from(!is_fresh(item.status));
        let ready_rank = |item: &Match| u8::from(item.status != Status::Ready);
        let value = |item: &Match| item.result.as_ref().map(|result| result.expected_pence);
        let gap_a = odds_gap_units(a);
        let gap_b = odds_gap_units(b);

        let primary = match mode {
            Mode::Freebet => value(b).cmp(&value(a)).then(gap_a.cmp(&gap_b)),
            Mode::Qualifying | Mode::Manual => gap_a.cmp(&gap_b).then(value(b).cmp(&value(a))),
        };

        fresh_rank(a)
            .cmp(&fresh_rank(b))
            .then(primary)
            .then(ready_rank(a).cmp(&ready_rank(b)))
            .then(a.fixture.starts_at.cmp(&b.fixture.starts_at))
            .then(a.fixture.id.cmp(&b.fixture.id))
            .then(a.selection.cmp(&b.selection))
    });
    matches.truncate(limit.clamp(5, 100));
}

/// Counts upcoming fixtures in `saved` that carry a fresh, valid back-odds quote for `feed`.
pub(super) fn current_back_fixtures(saved: &Saved, feed: &Feed, now: DateTime<Utc>) -> usize {
    saved
        .snapshot
        .events
        .iter()
        .filter(|event| {
            if event.commence_time <= now
                || event.id.is_empty()
                || event.id.len() > 128
                || event.away_team.is_empty()
            {
                return false;
            }
            let Some(back) = market(event, &feed.back, "h2h") else {
                return false;
            };
            back.1.outcomes.iter().any(|outcome| {
                (1.0 < outcome.price && outcome.price <= 10_000.0)
                    && quote_time(outcome, back).is_some_and(|time| {
                        quote_status(saved, Some((time, time)), Some(0.0), now) == Status::Ready
                    })
            })
        })
        .count()
}

fn eligible(event: &Event, search: &Search, now: DateTime<Utc>) -> bool {
    let start = event.commence_time;
    !event.id.is_empty()
        && event.id.len() <= 128
        && !event.away_team.is_empty()
        && start > now
        && start <= now + Duration::hours(i64::from(search.hours))
        && search
            .deadline
            .is_none_or(|due| start.with_timezone(&London).date_naive() <= due)
}

fn matches_for_event(
    event: &Event,
    league: &str,
    feed: &Feed,
    search: &Search,
    saved: &Saved,
    now: DateTime<Utc>,
) -> Vec<Match> {
    let Some((back, lay)) =
        market(event, &feed.back, "h2h").zip(market(event, feed.lay, "h2h_lay"))
    else {
        return Vec::new();
    };
    back.1
        .outcomes
        .iter()
        .filter_map(|outcome| {
            let opposite = one(lay
                .1
                .outcomes
                .iter()
                .filter(|other| other.name == outcome.name))?;
            one(back
                .1
                .outcomes
                .iter()
                .filter(|other| other.name == outcome.name))?;
            let prices = Prices {
                back: outcome.price,
                lay: opposite.price,
                stake: search.stake,
                commission: search.settings.commission,
                mode: search.mode,
                stake_returned: search.stake_returned,
            };
            let result = calculate(prices).ok()?;
            if !search.filters.allows_prices(prices, &result) {
                return None;
            }
            let available = opposite.bet_limit.filter(|n| n.is_finite() && *n >= 0.0);
            if available.is_some_and(|size| size < search.filters.required_size(&result))
                || (search.filters.min_liquidity.is_some() && available.is_none())
            {
                return None;
            }
            let times = quote_time(outcome, back).zip(quote_time(opposite, lay));
            let status = quote_status(saved, times, available, now);
            let links = MatchLinks {
                back: links::resolve_back(
                    &search.book_id,
                    &search.bookmaker,
                    &feed.back,
                    search.mapped_from.is_some(),
                    outcome.link.as_deref(),
                    back.1.link.as_deref(),
                    back.0.link.as_deref(),
                ),
                lay: Some(links::resolve_lay(
                    search.settings.exchange,
                    search.mapped_exchange.is_some(),
                    opposite.link.as_deref(),
                    lay.1.link.as_deref(),
                    lay.0.link.as_deref(),
                )),
            };
            let fresh = is_fresh(status);
            let odds_diff = fresh.then(|| ((prices.lay - prices.back).abs() * 10_000.0).round() / 10_000.0);
            Some(Match {
                fixture: Fixture {
                    id: event.id.clone(),
                    league: league.to_owned(),
                    starts_at: event.commence_time,
                },
                event: format!("{} v {}", event.home_team, event.away_team),
                selection: outcome.name.clone(),
                status,
                available,
                prices: fresh.then_some(prices),
                result: fresh.then_some(result),
                odds_diff,
                links,
            })
        })
        .collect()
}

fn market<'a>(event: &'a Event, venue: &str, market: &str) -> Option<(&'a Firm, &'a Market)> {
    let firm = one(event.bookmakers.iter().filter(|firm| firm.key == venue))?;
    let market = one(firm.markets.iter().filter(|item| item.key == market))?;
    Some((firm, market))
}

fn one<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let item = items.next()?;
    items.next().is_none().then_some(item)
}

fn quote_time(outcome: &Outcome, (firm, market): (&Firm, &Market)) -> Option<DateTime<Utc>> {
    outcome
        .last_update
        .or(market.last_update)
        .or(firm.last_update)
}

fn quote_status(
    saved: &Saved,
    times: Option<(DateTime<Utc>, DateTime<Utc>)>,
    available: Option<f64>,
    now: DateTime<Utc>,
) -> Status {
    if saved.expires_at <= now
        || times.is_some_and(|(back, lay)| back.min(lay) <= now - Duration::hours(saved.hours))
    {
        return Status::Expired;
    }
    let clock_limit = now + Duration::minutes(1);
    if saved.snapshot.fetched_at > clock_limit
        || times.is_none_or(|(back, lay)| back.max(lay) > clock_limit)
    {
        return Status::Unverified;
    }
    if available.is_none() {
        return Status::CheckLiquidity;
    }
    Status::Ready
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        calculator::Mode,
        settings::{Exchange, Settings, Source},
        tasks::Filters,
    };
    use chrono::TimeZone;

    fn sample_feed() -> Feed {
        Feed {
            key: "soccer_epl/coral/smarkets".into(),
            back: "coral".into(),
            lay: "smarkets",
            remote_back: "coral".into(),
            remote_lay: "smarkets",
        }
    }

    fn sample_search(filters: Filters) -> Search {
        Search {
            book_id: "coral".into(),
            bookmaker: "Coral".into(),
            sport: "football".into(),
            scope_label: "Premier League".into(),
            leagues: vec!["soccer_epl".into()],
            next_3_days: false,
            settings: Settings {
                exchange: Exchange::Smarkets,
                commission: 2.0,
                stake: 10.0,
                ..Settings::default()
            },
            source: Source::TheOddsApi,
            resolved_exchange: Some(Exchange::Smarkets),
            mapped_exchange: None,
            targets: vec![super::super::FeedTarget {
                league: "soccer_epl".into(),
                feed: sample_feed(),
            }],
            mapped_from: None,
            reference_book: None,
            has_task_filters: false,
            mode: Mode::Qualifying,
            stake: 10.0,
            stake_returned: false,
            deadline: None,
            filters,
            hours: 24,
        }
    }

    fn event_with(
        id: &str,
        starts_at: DateTime<Utc>,
        back: f64,
        lay: f64,
        updated: Option<DateTime<Utc>>,
        limit: Option<f64>,
    ) -> Event {
        Event {
            id: id.into(),
            home_team: "Arsenal".into(),
            away_team: "Chelsea".into(),
            commence_time: starts_at,
            bookmakers: vec![
                Firm {
                    key: "coral".into(),
                    last_update: updated,
                    link: None,
                    markets: vec![Market {
                        key: "h2h".into(),
                        last_update: updated,
                        link: None,
                        outcomes: vec![Outcome {
                            name: "Home".into(),
                            price: back,
                            last_update: updated,
                            bet_limit: None,
                            link: None,
                        }],
                    }],
                },
                Firm {
                    key: "smarkets".into(),
                    last_update: updated,
                    link: None,
                    markets: vec![Market {
                        key: "h2h_lay".into(),
                        last_update: updated,
                        link: None,
                        outcomes: vec![Outcome {
                            name: "Home".into(),
                            price: lay,
                            last_update: updated,
                            bet_limit: limit,
                            link: None,
                        }],
                    }],
                },
            ],
        }
    }

    #[test]
    fn ranks_ready_matches_best_first_and_flags_quote_issues() {
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
        let kickoff = now + Duration::hours(4);
        let fresh = Some(now - Duration::minutes(5));
        let stale = Some(now - Duration::hours(7));
        let future_clock = Some(now + Duration::minutes(5));

        let saved = Saved {
            snapshot: super::super::cache::Snapshot {
                fetched_at: now - Duration::minutes(5),
                events: vec![
                    event_with("worse", kickoff, 2.0, 2.2, fresh, Some(30.0)),
                    event_with("best", kickoff, 3.0, 3.05, fresh, Some(30.0)),
                    event_with("no-liq", kickoff, 3.0, 3.05, fresh, None),
                    event_with("low-liq", kickoff, 3.0, 3.05, fresh, Some(2.0)),
                    event_with("stale", kickoff, 3.0, 3.05, stale, Some(30.0)),
                    event_with("future", kickoff, 3.0, 3.05, future_clock, Some(30.0)),
                    event_with("too-far", now + Duration::hours(48), 3.0, 3.05, fresh, Some(30.0)),
                ],
            },
            hours: 6,
            expires_at: now + Duration::hours(5),
        };

        let feed = sample_feed();
        let results = rank_for_league(&saved, &sample_search(Filters::default()), "soccer_epl", &feed, now);
        let ids: Vec<(&str, Status)> = results
            .iter()
            .map(|row| (row.fixture.id.as_str(), row.status))
            .collect();

        assert_eq!(ids[0], ("best", Status::Ready));
        assert_eq!(ids[1], ("no-liq", Status::CheckLiquidity));
        assert_eq!(ids[2], ("worse", Status::Ready));
        assert!(results[0].prices.is_some());
        assert!(results[1].prices.is_some());
        assert_eq!(results[0].odds_diff, Some(0.05));
        assert!(ids.contains(&("stale", Status::Expired)));
        assert!(ids.contains(&("future", Status::Unverified)));
        assert!(!ids.iter().any(|(id, _)| *id == "low-liq" || *id == "too-far"));
        assert!(
            results
                .iter()
                .filter(|row| matches!(row.status, Status::Expired | Status::Unverified))
                .all(|row| row.prices.is_none() && row.result.is_none() && row.odds_diff.is_none())
        );

        assert_eq!(current_back_fixtures(&saved, &feed, now), 5);
    }

    #[test]
    fn qualifying_mode_sorts_closest_odds_first_to_furthest() {
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
        let fresh = Some(now - Duration::minutes(5));
        let saved = Saved {
            snapshot: super::super::cache::Snapshot {
                fetched_at: now - Duration::minutes(5),
                events: vec![
                    event_with("far", now + Duration::hours(1), 5.0, 5.8, fresh, None),
                    event_with("medium", now + Duration::hours(2), 4.0, 4.2, fresh, None),
                    event_with("closest", now + Duration::hours(4), 2.0, 2.02, fresh, None),
                    event_with("close", now + Duration::hours(3), 3.0, 3.05, fresh, Some(50.0)),
                ],
            },
            hours: 6,
            expires_at: now + Duration::hours(5),
        };
        let feed = sample_feed();
        let results = rank_for_league(
            &saved,
            &sample_search(Filters::default()),
            "soccer_epl",
            &feed,
            now,
        );
        let ordered: Vec<&str> = results.iter().map(|row| row.fixture.id.as_str()).collect();
        assert_eq!(ordered, vec!["closest", "close", "medium", "far"]);
        assert_eq!(results[0].odds_diff, Some(0.02));
        assert_eq!(results[1].odds_diff, Some(0.05));
        assert_eq!(results[2].odds_diff, Some(0.2));
        assert_eq!(results[3].odds_diff, Some(0.8));
    }
}
