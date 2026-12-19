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
    calculator::{Calculation, Prices, calculate},
    calculators::{MoneyBackInput, MoneyBackResult, calculate_money_back},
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub money_back: Option<MoneyBackResult>,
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
    let mut matches: Vec<_> = candidates(saved, search, league, feed, now).collect();
    sort_and_limit(&mut matches, usize::from(search.settings.max_matches));
    matches
}

/// Yield eligible quotes before the singles result limit so accas can use every fixture.
pub(super) fn candidates<'a>(
    saved: &'a Saved,
    search: &'a Search,
    league: &'a str,
    feed: &'a Feed,
    now: DateTime<Utc>,
) -> impl Iterator<Item = Match> + 'a {
    saved
        .snapshot
        .events
        .iter()
        .filter(move |event| eligible(event, search, now))
        .flat_map(move |event| matches_for_event(event, league, feed, search, saved, now))
}

/// Returns `true` when the match carries live, unexpired quotes (with or without reported depth).
fn is_fresh(status: Status) -> bool {
    matches!(status, Status::Ready | Status::CheckLiquidity)
}

/// Rank by the worse outcome after commission and lay-stake rounding.
/// For equal returns prefer confirmed depth, then the tighter displayed spread.
pub fn sort_and_limit(matches: &mut Vec<Match>, limit: usize) {
    matches.sort_by(|a, b| {
        let value = |item: &Match| item.result.as_ref().map(|result| result.expected_pence);
        let gap = |item: &Match| item.odds_diff.unwrap_or(f64::INFINITY);

        value(b)
            .cmp(&value(a))
            .then_with(|| (b.status == Status::Ready).cmp(&(a.status == Status::Ready)))
            .then_with(|| gap(a).total_cmp(&gap(b)))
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
            let (result, money_back) = if let Some(mb) = search.money_back {
                let mb_result = calculate_money_back(&MoneyBackInput {
                    back: outcome.price,
                    lay: opposite.price,
                    stake: search.stake,
                    commission: search.settings.commission,
                    refund_amount: mb.refund_amount,
                    retention_pct: mb.retention_pct,
                    trigger_probability_pct: mb.trigger_probability_pct,
                    underlay: false,
                })
                .ok()?;
                let calc = Calculation {
                    lay_stake: mb_result.lay_stake,
                    liability: mb_result.liability,
                    cash: mb_result.cash,
                    win: mb_result.win,
                    lose: mb_result.lose_with_refund,
                    expected_pence: mb_result.expected_pence,
                };
                (calc, Some(mb_result))
            } else {
                (calculate(prices).ok()?, None)
            };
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
                money_back: fresh.then_some(money_back).flatten(),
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
                mapped_from: None,
            }],
            mapped_from: None,
            reference_book: None,
            has_task_filters: false,
            mode: Mode::Qualifying,
            stake: 10.0,
            stake_returned: false,
            money_back: None,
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
    fn qualifying_prefers_lower_loss_even_with_a_wider_gap() {
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
        let fresh = Some(now - Duration::minutes(5));
        let saved = Saved {
            snapshot: super::super::cache::Snapshot {
                fetched_at: now - Duration::minutes(5),
                events: vec![
                    event_with("far", now + Duration::hours(1), 5.0, 5.8, fresh, None),
                    event_with("medium", now + Duration::hours(2), 4.0, 4.06, fresh, None),
                    event_with("closest", now + Duration::hours(4), 2.0, 2.02, fresh, None),
                    event_with("close", now + Duration::hours(3), 1.5, 1.55, fresh, Some(50.0)),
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
        assert_eq!(ordered, vec!["closest", "medium", "close", "far"]);
        assert_eq!(results[0].odds_diff, Some(0.02));
        assert_eq!(results[1].odds_diff, Some(0.06));
        assert_eq!(results[2].odds_diff, Some(0.05));
        assert_eq!(results[3].odds_diff, Some(0.8));
    }

    #[test]
    fn money_back_finder_ranks_highest_guaranteed_profit_first() {
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
        let fresh = Some(now - Duration::minutes(5));
        let saved = Saved {
            snapshot: super::super::cache::Snapshot {
                fetched_at: now - Duration::minutes(5),
                events: vec![
                    event_with("low-odds", now + Duration::hours(2), 1.5, 1.52, fresh, Some(50.0)),
                    event_with("high-odds", now + Duration::hours(3), 6.0, 6.1, fresh, Some(50.0)),
                    event_with("mid-odds", now + Duration::hours(4), 3.0, 3.05, fresh, Some(50.0)),
                ],
            },
            hours: 6,
            expires_at: now + Duration::hours(5),
        };
        let mut search = sample_search(Filters::default());
        search.money_back = Some(crate::calculators::MoneyBackScope {
            refund_amount: 10.0,
            retention_pct: 75.0,
            trigger_probability_pct: None,
            sequential_only: false,
        });
        let feed = sample_feed();
        let results = rank_for_league(&saved, &search, "soccer_epl", &feed, now);
        let ordered: Vec<&str> = results.iter().map(|row| row.fixture.id.as_str()).collect();
        // Higher odds extract much more guaranteed profit on risk-free money-back offers!
        assert_eq!(ordered, vec!["high-odds", "mid-odds", "low-odds"]);
        let best_mb = results[0].money_back.as_ref().unwrap();
        assert!(best_mb.expected_pence > 580);
        assert!(best_mb.expected_pence > results[2].money_back.as_ref().unwrap().expected_pence);
    }
}
