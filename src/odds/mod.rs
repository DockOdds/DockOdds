//! ============================================================================
//! Module:      crate::odds
//! Purpose:     Saved odds board construction, match selection, and search scope.
//! Details:     Compares cached bookmaker/exchange snapshots for zero credits,
//!              resolves fallback bookmaker/exchange mappings, and enriches
//!              selected matches with direct Smarkets event links.
//! ============================================================================

pub mod accas;
pub mod availability;
pub mod cache;
pub mod links;
mod providers;
#[cfg(test)]
pub use providers::Budget;
mod rank;
pub mod refresh;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Europe::London;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    books,
    calculator::{Mode, valid_boost_pct},
    calculators::MoneyBackScope,
    football,
    server::{App, Error, Result, Shared},
    settings::{self, Exchange, Settings, Source, valid_stake},
    store,
    tasks::{self, Filters},
};
use cache::Feed;
use rank::Match;

const HOURS_PER_DAY: u16 = 24;

#[derive(Clone, Debug, Deserialize)]
pub struct Scope {
    book: Option<String>,
    #[serde(default)]
    sport: Option<String>,
    league: Option<String>,
    #[serde(default)]
    next_3_days: bool,
    task_id: Option<String>,
    stake: Option<f64>,
    mode: Option<Mode>,
    #[serde(default)]
    stake_returned: bool,
    #[serde(default)]
    boost_pct: Option<f64>,
    #[serde(default)]
    money_back: Option<MoneyBackScope>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FeedTarget {
    pub league: String,
    pub feed: Feed,
    pub mapped_from: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Search {
    book_id: String,
    bookmaker: String,
    sport: String,
    scope_label: String,
    leagues: Vec<String>,
    next_3_days: bool,
    settings: Settings,
    source: Source,
    resolved_exchange: Option<Exchange>,
    mapped_exchange: Option<&'static str>,
    targets: Vec<FeedTarget>,
    mapped_from: Option<String>,
    reference_book: Option<String>,
    has_task_filters: bool,
    mode: Mode,
    stake: f64,
    stake_returned: bool,
    boost_pct: Option<f64>,
    money_back: Option<MoneyBackScope>,
    deadline: Option<NaiveDate>,
    filters: Filters,
    hours: u16,
}

#[derive(Deserialize)]
#[serde(default)]
struct Placement {
    hours: u16,
    qualifying: Filters,
    freebet: Filters,
    reference_book: Option<String>,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            hours: 168,
            qualifying: Filters::default(),
            freebet: Filters::default(),
            reference_book: None,
        }
    }
}

/// Resolve the singles scope for comparisons.
fn search(app: &App, db: &Connection, input: &Scope) -> Result<Search> {
    let (search, _) = search_for_format(app, db, input, tasks::Format::Single)?;
    Ok(search)
}

/// Resolve a refresh scope for either standalone searches or any single/acca to-do.
fn search_for_refresh(app: &App, db: &Connection, input: &Scope) -> Result<Search> {
    let format = match input.task_id.as_deref() {
        Some(id) => tasks::find(db, id)?.task.format,
        None => tasks::Format::Single,
    };
    let (search, _) = search_for_format(app, db, input, format)?;
    Ok(search)
}

/// Builds the list of configured API odds providers for inline switching prompts.
fn available_providers(app: &App, active: Source) -> Result<Vec<AvailableProvider>> {
    let mut providers = Vec::with_capacity(Source::API_PROVIDERS.len());
    for &candidate in Source::API_PROVIDERS {
        if settings::provider_key(app, candidate)?.is_some() {
            providers.push(AvailableProvider {
                id: candidate,
                name: candidate.name(),
                active: candidate == active,
            });
        }
    }
    Ok(providers)
}

/// Resolves fallback feed targets from the configured reference bookmaker, if active and distinct.
fn reference_targets(
    db: &Connection,
    search: &Search,
) -> Result<Option<(String, Vec<FeedTarget>)>> {
    let Some(exchange) = search.resolved_exchange else {
        return Ok(None);
    };
    let Some(ref_id) = search
        .reference_book
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != search.book_id)
    else {
        return Ok(None);
    };
    let Ok(ref_book) = books::active(db, ref_id) else {
        return Ok(None);
    };
    let mut ref_targets = Vec::new();
    for league in &search.leagues {
        if let Some((feed, _)) =
            Feed::resolve(db, search.source, league, ref_id, &ref_book, exchange)?
        {
            ref_targets.push(FeedTarget {
                league: league.clone(),
                feed,
                mapped_from: Some(ref_book.name.clone()),
            });
        }
    }
    if ref_targets.is_empty() {
        Ok(None)
    } else {
        Ok(Some((ref_book.name, ref_targets)))
    }
}

/// Resolve one saved task and the search it permits in the current read transaction.
/// Returns the original task alongside its scope for format-specific validation.
fn search_for_format(
    app: &App,
    db: &Connection,
    input: &Scope,
    format: tasks::Format,
) -> Result<(Search, Option<tasks::Details>)> {
    let settings = settings::read(db)?;
    let source = settings::source(app, db)?;
    let task = input
        .task_id
        .as_deref()
        .map(|id| tasks::find(db, id))
        .transpose()?;
    if let Some(task) = &task {
        validate_task_scope(db, task, input, format)?;
    }
    let task_info = task.as_ref().map(|details| &details.task);
    let book_id = task_info
        .map(|task| &task.book)
        .or(input.book.as_ref())
        .ok_or_else(|| Error::bad("Choose a bookmaker."))?;
    let requested_league = task_info
        .and_then(|task| task.plan.league.as_deref())
        .or(input.league.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let (sport_id, scope_label, leagues, next_3_days) = if let Some(league_key) = requested_league {
        let (sport, league) = football::find_league_for(db, source, league_key)?
            .ok_or_else(|| Error::bad("Choose a supported sport league."))?;
        (sport.id, league.name, vec![league.key], input.next_3_days)
    } else {
        let sport = match input
            .sport
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(id) => football::find_sport_for(db, source, id)?
                .ok_or_else(|| Error::bad("Choose a configured sport."))?,
            None => football::default_sport_for(db, source)?,
        };
        let keys: Vec<String> = sport.leagues.iter().map(|item| item.key.clone()).collect();
        if keys.is_empty() {
            return Err(Error::bad("This sport has no configured league keys."));
        }
        let days = settings
            .match_days
            .clamp(settings::MIN_MATCH_DAYS, settings::MAX_MATCH_DAYS);
        let unit = if days == 1 { "day" } else { "days" };
        (
            sport.id,
            format!("{} (next {days} {unit})", sport.name),
            keys,
            true,
        )
    };

    let book = books::active(db, book_id)?;
    let mode = task_info
        .map(|task| task.mode)
        .or(input.mode)
        .unwrap_or_default();
    let stake = task_info
        .and_then(|task| task.stake)
        .or(input.stake)
        .unwrap_or(settings.stake);
    if !valid_stake(stake) || mode == Mode::Manual {
        return Err(Error::bad(
            "Choose a matched bet type and a positive stake.",
        ));
    }
    let boost_pct = if mode == Mode::Boost {
        task_info.and_then(|task| task.plan.boost_pct).or(input.boost_pct)
    } else {
        None
    };
    if mode == Mode::Boost && !boost_pct.is_some_and(valid_boost_pct) {
        return Err(Error::bad(
            "Enter a profit boost percentage above 0% and up to 1,000%.",
        ));
    }
    if let Some(mb) = input.money_back {
        mb.validate()?;
    }
    let stake_returned =
        task_info.map_or(input.stake_returned, |task| task.plan.free_stake_returned);
    let placement = store::get::<Placement>(db, "settings", "placement")?.unwrap_or_default();
    let (settings_min_odds, settings_max_odds) = settings.odds_bounds(mode);
    let mut preferred = if (input.money_back.is_some() || mode == Mode::Boost) && task_info.is_none() {
        // Standalone money-back and boosted searches span all odds so highest-profit matches rank first.
        Filters {
            min_back: None,
            max_back: None,
            max_liability: placement.qualifying.max_liability,
            min_liquidity: placement.qualifying.min_liquidity,
        }
    } else if mode == Mode::Freebet {
        placement.freebet
    } else {
        placement.qualifying
    };
    if (input.money_back.is_none() && mode != Mode::Boost) || task_info.is_some() {
        if settings_min_odds.is_some() {
            preferred.min_back = settings_min_odds;
        }
        if settings_max_odds.is_some() {
            preferred.max_back = settings_max_odds;
        }
    }

    let (resolved_exchange, mapped_exchange) =
        match settings.resolve_exchange_for_leagues(source, &leagues) {
            Some((exchange, mapped)) => (Some(exchange), mapped),
            None => (None, None),
        };

    let mut targets = Vec::new();
    let mut mapped_from = None;
    if let Some(exchange) = resolved_exchange {
        for league in &leagues {
            if let Some((feed, mapped)) =
                Feed::resolve(db, source, league, book_id, &book, exchange)?
            {
                if mapped_from.is_none() {
                    mapped_from = mapped.clone();
                }
                targets.push(FeedTarget {
                    league: league.clone(),
                    feed,
                    mapped_from: mapped,
                });
            }
        }
    }

    let match_days = settings
        .match_days
        .clamp(settings::MIN_MATCH_DAYS, settings::MAX_MATCH_DAYS);
    let hours = if next_3_days {
        u16::from(match_days).saturating_mul(HOURS_PER_DAY)
    } else {
        placement.hours.clamp(1, 168)
    };

    let has_task_filters = task_info.is_some();
    let resolved = Search {
        book_id: book_id.clone(),
        bookmaker: book.name,
        sport: sport_id,
        scope_label,
        leagues,
        next_3_days,
        source,
        mode,
        settings,
        resolved_exchange,
        mapped_exchange,
        targets,
        mapped_from,
        reference_book: placement.reference_book,
        has_task_filters,
        stake,
        stake_returned: mode == Mode::Freebet && stake_returned,
        boost_pct,
        money_back: input.money_back,
        deadline: task.as_ref().and_then(tasks::Details::deadline),
        filters: task_info.map_or(preferred, |task| {
            apply_placement(task.plan.filters, preferred)
        }),
        hours,
    };
    Ok((resolved, task))
}

/// Reject requests that would use another bet format, bookmaker or required league.
fn validate_task_scope(
    db: &Connection,
    task: &tasks::Details,
    input: &Scope,
    format: tasks::Format,
) -> Result<()> {
    task.require_format_in(db, format)?;
    if !task.can_match_football() {
        return Err(Error::bad(
            "Use manual entry after checking the offer's market requirements.",
        ));
    }
    if input
        .book
        .as_ref()
        .is_some_and(|book| book != &task.task.book)
        || task
            .task
            .plan
            .league
            .as_ref()
            .zip(input.league.as_deref().filter(|value| !value.is_empty()))
            .is_some_and(|(required, picked)| required != picked)
    {
        return Err(Error::bad(
            "Choose the bookmaker and league from the to-do.",
        ));
    }
    Ok(())
}

/// Merges task-specific requirements with user-configured Settings odds and liquidity defaults.
fn apply_placement(mut required: Filters, preferred: Filters) -> Filters {
    let min_back = required.min_back.or_else(|| {
        preferred
            .min_back
            .filter(|&min| required.max_back.is_none_or(|max| min <= max))
    });
    let max_back = required.max_back.or_else(|| {
        preferred
            .max_back
            .filter(|&max| min_back.is_none_or(|min| min <= max))
    });
    required.min_back = min_back;
    required.max_back = max_back;
    required.max_liability = required
        .max_liability
        .into_iter()
        .chain(preferred.max_liability)
        .reduce(f64::min);
    required.min_liquidity = required
        .min_liquidity
        .into_iter()
        .chain(preferred.min_liquidity)
        .reduce(f64::max);
    required
}

#[derive(Serialize)]
pub struct AvailableProvider {
    id: Source,
    name: &'static str,
    active: bool,
}

#[derive(Serialize)]
pub struct Board {
    provider: Source,
    exchange_linked: bool,
    mapped_exchange: Option<&'static str>,
    feed_linked: bool,
    mapped_from: Option<String>,
    provider_configured: bool,
    available_providers: Vec<AvailableProvider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage_note: Option<&'static str>,
    deadline_passed: bool,
    sport: String,
    next_3_days: bool,
    similar_exchanges: Vec<availability::SimilarExchange>,
    similar_books: Vec<availability::SimilarBook>,
    last_refreshed_at: Option<DateTime<Utc>>,
    matches: Vec<Match>,
}

/// Returns the most recent `fetched_at` timestamp among saved snapshots for `targets`.
fn newest_snapshot_at(
    db: &Connection,
    source: Source,
    targets: &[FeedTarget],
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    let mut latest: Option<DateTime<Utc>> = None;
    for target in targets {
        if let Some(saved) = cache::load(db, source, &target.feed, now)? {
            latest = Some(match latest {
                Some(prev) => prev.max(saved.snapshot.fetched_at),
                None => saved.snapshot.fetched_at,
            });
        }
    }
    Ok(latest)
}

fn rank_targets(
    db: &Connection,
    search: &Search,
    targets: &[FeedTarget],
    now: DateTime<Utc>,
) -> Result<Vec<Match>> {
    let mut matches = Vec::new();
    for target in targets {
        if let Some(saved) = cache::load(db, search.source, &target.feed, now)? {
            matches.extend(rank::rank_for_league(
                &saved,
                search,
                &target.league,
                &target.feed,
                now,
            ));
        }
    }
    rank::sort_and_limit(&mut matches, usize::from(search.settings.max_matches));
    Ok(matches)
}

fn board(app: &App, db: &Connection, search: &Search, now: DateTime<Utc>) -> Result<Board> {
    let mut mapped_from = search.mapped_from.clone();
    let mut matches = rank_targets(db, search, &search.targets, now)?;
    let mut last_refreshed_at = newest_snapshot_at(db, search.source, &search.targets, now)?;
    let has_settings_odds = search.settings.odds_bounds(search.mode) != (None, None);
    if matches.is_empty()
        && !search.has_task_filters
        && !has_settings_odds
        && search.filters != Filters::default()
    {
        let relaxed = Search {
            filters: Filters::default(),
            ..search.clone()
        };
        matches = rank_targets(db, &relaxed, &search.targets, now)?;
    }

    if matches.is_empty()
        && !search.targets.is_empty()
        && let Some((ref_name, ref_targets)) = reference_targets(db, search)?
    {
        let ref_search = Search {
            mapped_from: Some(ref_name.clone()),
            ..search.clone()
        };
        let mut ref_matches = rank_targets(db, &ref_search, &ref_targets, now)?;
        if ref_matches.is_empty()
            && !ref_search.has_task_filters
            && ref_search.filters != Filters::default()
        {
            let relaxed = Search {
                filters: Filters::default(),
                ..ref_search
            };
            ref_matches = rank_targets(db, &relaxed, &ref_targets, now)?;
        }
        if !ref_matches.is_empty() {
            matches = ref_matches;
            mapped_from = Some(ref_name);
            if let Some(ref_at) = newest_snapshot_at(db, search.source, &ref_targets, now)? {
                last_refreshed_at = Some(match last_refreshed_at {
                    Some(prev) => prev.max(ref_at),
                    None => ref_at,
                });
            }
        }
    }

    let deadline_passed = search
        .deadline
        .is_some_and(|due| due < now.with_timezone(&London).date_naive());
    let similar_exchanges =
        if search.resolved_exchange.is_none() && search.source != Source::Manual && !deadline_passed {
            let book = books::active(db, &search.book_id)?;
            availability::similar_exchange_candidates(
                db,
                search.source,
                &search.leagues,
                &search.book_id,
                &book,
                search.settings.exchange,
                now,
            )?
        } else {
            Vec::new()
        };
    let similar_books = if let Some(exchange) = search.resolved_exchange
        && (search.targets.is_empty() || matches.is_empty())
        && search.source != Source::Manual
        && !deadline_passed
    {
        availability::similar_candidates_for_leagues(
            db,
            search.source,
            exchange,
            &search.leagues,
            &search.book_id,
            search.targets.is_empty(),
            now,
        )?
    } else {
        Vec::new()
    };
    let available_providers = available_providers(app, search.source)?;
    let is_propline_racing = search.source == Source::PropLine
        && search
            .leagues
            .iter()
            .any(|league| cache::is_racing_league(league));
    let using_racing_ref = is_propline_racing
        && search
            .targets
            .iter()
            .any(|target| target.feed.remote_back == cache::PROPLINE_RACING_REFERENCE);
    let coverage_note = if is_propline_racing && search.resolved_exchange.is_none() {
        Some(
            "PropLine horse racing requires Betfair Exchange (Smarkets is not covered on PropLine's racing feed). Link Betfair Exchange as your matched exchange below.",
        )
    } else if using_racing_ref {
        Some(
            "PropLine does not carry UK bookmaker horse racing feeds (such as 10bet or Paddy Power); showing Betfair Exchange reference prices (with +1 tick lay estimates where PropLine omits lay depth) — verify live bookmaker back odds and exchange lay liquidity before placing.",
        )
    } else if is_propline_racing && (search.targets.is_empty() || matches.is_empty()) {
        Some(
            "PropLine horse racing covers UK & Irish races via Betfair Exchange and AU races via TAB AU / PointsBet AU (races starting within 24h).",
        )
    } else {
        None
    };
    Ok(Board {
        provider: search.source,
        exchange_linked: search.resolved_exchange.is_some(),
        mapped_exchange: search.mapped_exchange,
        feed_linked: !search.targets.is_empty(),
        mapped_from,
        provider_configured: settings::provider_key(app, search.source)?.is_some(),
        available_providers,
        coverage_note,
        deadline_passed,
        sport: search.sport.clone(),
        next_3_days: search.next_3_days,
        similar_exchanges,
        similar_books,
        last_refreshed_at,
        matches,
    })
}

/// HTTP handler for `POST /api/matches`; ranks saved matches for the requested scope.
pub async fn list(State(app): State<Shared>, Json(input): Json<Scope>) -> Result<Json<Board>> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let search = search(&app, &tx, &input)?;
    Ok(Json(board(&app, &tx, &search, Utc::now())?))
}

#[derive(Deserialize)]
pub struct Selection {
    scope: Scope,
    event_id: String,
    selection: String,
}

/// HTTP handler for `POST /api/matches/select`; validates and loads a single match into the calculator.
pub async fn select(
    State(app): State<Shared>,
    Json(input): Json<Selection>,
) -> Result<Json<Match>> {
    let list = list(State(app.clone()), Json(input.scope)).await?.0;
    let mut selected = list
        .matches
        .into_iter()
        .find(|row| row.fixture.id == input.event_id && row.selection == input.selection)
        .ok_or(Error(
            StatusCode::CONFLICT,
            "That selection changed. Compare the saved matches again.",
        ))?;
    let active_exchange = settings::read(&app.store.open()?)?.exchange;
    let needs_smarkets_match = active_exchange == Exchange::Smarkets
        && selected
            .links
            .lay
            .as_ref()
            .is_none_or(|link| link.kind == links::LinkKind::Homepage);
    if needs_smarkets_match
        && let Some(link) = links::enrich_smarkets_link(
            app.refresh.client(),
            &app.store,
            &selected.fixture.id,
            &selected.event,
            &selected.fixture.league,
            selected.fixture.starts_at,
        )
        .await
    {
        selected.links.lay = Some(link);
    }
    Ok(Json(selected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_placement_merges_settings_odds_without_overriding_task_bounds() {
        let preferred = Filters {
            min_back: Some(1.5),
            max_back: Some(5.0),
            max_liability: Some(50.0),
            min_liquidity: Some(10.0),
        };

        let inherited = apply_placement(Filters::default(), preferred);
        assert_eq!(inherited.min_back, Some(1.5));
        assert_eq!(inherited.max_back, Some(5.0));

        let task_min_only = Filters {
            min_back: Some(2.0),
            ..Filters::default()
        };
        let merged = apply_placement(task_min_only, preferred);
        assert_eq!(merged.min_back, Some(2.0));
        assert_eq!(merged.max_back, Some(5.0));

        let task_high_min = Filters {
            min_back: Some(6.0),
            ..Filters::default()
        };
        let high_merged = apply_placement(task_high_min, preferred);
        assert_eq!(high_merged.min_back, Some(6.0));
        assert_eq!(high_merged.max_back, None);
    }
}
