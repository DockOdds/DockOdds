//! ============================================================================
//! Module:      crate::odds::accas
//! Purpose:     Find accumulators using the existing saved singles markets.
//! Details:     Read a single SQLite snapshot, check each leg independently and
//!              release the transaction before comparing combinations.
//! ============================================================================

mod combinations;

use std::collections::HashSet;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    calculator::pence,
    calculators::MoneyBackScope,
    football,
    ledger::Fixture,
    server::{App, Error, Result, Shared},
    settings::{Exchange, MAX_MAX_MATCHES, MIN_MAX_MATCHES, valid_stake},
    tasks::{AccaRules, Details, Format, Task},
};

use super::{Scope, Search, cache, rank, search_for_format};
use combinations::Acca;

const MAX_QUOTES: usize = 1_024;
const MAX_BOOK_ID: usize = 100;
const MAX_TASK_ID: usize = 128;
const MAX_FIXTURE_ID: usize = 128;
const MAX_SELECTION_BYTES: usize = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub(crate) book: String,
    pub(crate) task_id: Option<String>,
    sport: Option<String>,
    league: Option<String>,
    stake: Option<f64>,
    #[serde(default)]
    money_back: Option<MoneyBackScope>,
    #[serde(flatten)]
    rules: AccaRules,
}

#[derive(Serialize)]
pub struct Board {
    accas: Vec<Acca>,
    fixtures: usize,
    limited: bool,
    mapped_exchange: Option<&'static str>,
    last_refreshed_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(crate) struct Pick {
    fixture: Fixture,
    selection: String,
    back: f64,
    lay: f64,
}

#[derive(Serialize)]
pub(crate) struct RecordedAcca {
    #[serde(flatten)]
    comparison: Acca,
    stake_pence: i64,
    stake_returned: bool,
    mapped_exchange: Option<&'static str>,
}

#[derive(Clone, Serialize)]
struct Leg {
    fixture: Fixture,
    event: String,
    selection: String,
    back: f64,
    lay: f64,
    available: Option<f64>,
    #[serde(skip)]
    feed: String,
    #[serde(skip)]
    mapped_from: Option<String>,
}

/// Compare saved odds for a standalone or to-do accumulator search.
///
/// Returns ranked comparisons or a validation, storage or worker error.
/// A product of single lay prices is never sent to the singles calculator.
pub async fn list(State(app): State<Shared>, Json(input): Json<Request>) -> Result<Json<Board>> {
    input.validate()?;
    tokio::task::spawn_blocking(move || {
        let mut db = app.store.open()?;
        let tx = db.transaction()?;
        let (scope, _) = input.resolve(&app, &tx)?;
        let (quotes, capped, last_refreshed_at) = load_quotes(&tx, &scope, &input.rules)?;
        drop(tx);

        let fixtures = quotes
            .iter()
            .map(|leg| &leg.fixture.id)
            .collect::<HashSet<_>>()
            .len();
        let limit = scope
            .settings
            .max_matches
            .clamp(MIN_MAX_MATCHES, MAX_MAX_MATCHES);
        let (accas, limited) = if let Some(mb) = input.money_back {
            combinations::best_money_back(
                quotes,
                &input.rules,
                usize::from(limit),
                scope.stake,
                scope.settings.commission,
                mb,
            )
        } else {
            combinations::closest(quotes, &input.rules, usize::from(limit))
        };
        Ok(Json(Board {
            accas,
            fixtures,
            limited: limited || capped,
            mapped_exchange: scope.mapped_exchange,
            last_refreshed_at,
        }))
    })
    .await
    .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Acca search failed."))?
}

impl Request {
    /// Rebuild just the selected combination in the ledger's write transaction.
    /// Reject changed prices, missing depth where required and expired or repeated legs.
    pub(crate) fn recheck(
        &self,
        app: &App,
        db: &Connection,
        exchange: Exchange,
        picks: &[Pick],
    ) -> Result<(Task, RecordedAcca)> {
        if picks.len() != self.rules.legs || self.stake.is_none() {
            return Err(Error::bad("Check the acca stake and number of legs."));
        }
        let (scope, details) = self.resolve(app, db)?;
        let task = details
            .ok_or_else(|| Error::bad("Open an acca to-do first."))?
            .task;
        if exchange != scope.settings.exchange {
            return Err(Error::bad("The exchange changed. Search saved odds again."));
        }
        let (mut quotes, _, _) = load_quotes(db, &scope, &self.rules)?;
        quotes.retain(|quote| picks.iter().any(|pick| pick.matches(quote)));
        let (mut matches, _) = combinations::closest(quotes, &self.rules, 1);
        let comparison = matches.pop().ok_or(Error(
            StatusCode::CONFLICT,
            "These legs or prices are no longer available. Search saved odds again.",
        ))?;
        let recorded = RecordedAcca {
            comparison,
            stake_pence: pence(scope.stake),
            stake_returned: scope.stake_returned,
            mapped_exchange: scope.mapped_exchange,
        };
        Ok((task, recorded))
    }

    /// Reject invalid identifiers, leg counts and price limits before opening the cache.
    pub(crate) fn validate(&self) -> Result<()> {
        if self.stake.is_some_and(|stake| !valid_stake(stake)) {
            return Err(Error::bad("Enter a positive stake up to £10,000."));
        }
        if !(1..=MAX_BOOK_ID).contains(&self.book.len())
            || self
                .task_id
                .as_ref()
                .is_some_and(|id| !(1..=MAX_TASK_ID).contains(&id.len()))
            || self
                .sport
                .as_deref()
                .is_some_and(|key| !football::valid_key(key))
            || self
                .league
                .as_deref()
                .is_some_and(|key| !football::valid_key(key))
        {
            return Err(Error::bad("Choose a valid bookmaker, sport and league."));
        }
        if let Some(mb) = self.money_back {
            mb.validate()?;
        }
        self.rules.validate()
    }

    /// Apply the saved bet type, stake, league, deadline and offer filters to every leg.
    /// Reject weakened acca limits before looking up any selections.
    fn resolve(&self, app: &App, db: &Connection) -> Result<(Search, Option<Details>)> {
        let input = Scope {
            book: Some(self.book.clone()),
            sport: self.sport.clone(),
            league: self.league.clone(),
            next_3_days: true,
            task_id: self.task_id.clone(),
            stake: self.stake,
            mode: None,
            stake_returned: false,
            money_back: None,
        };
        let (mut scope, details) = search_for_format(app, db, &input, Format::Accumulator)?;
        if scope.targets.is_empty() {
            return Err(Error::bad(
                "No linked feed for this bookmaker and exchange in this search.",
            ));
        }
        // Accas use their own odds bounds, retaining saved depth and liability checks.
        scope.filters.min_back = Some(self.rules.min_leg);
        scope.filters.max_back = None;
        if let Some(task) = details.as_ref().map(|details| &details.task) {
            if task.acca.is_some_and(|rules| !rules.permits(self.rules))
                || self
                    .stake
                    .is_some_and(|stake| pence(stake) != pence(scope.stake))
            {
                return Err(Error::bad(
                    "Keep the stake and acca requirements from the to-do.",
                ));
            }
            let offer = task.plan.filters;
            scope.filters.min_back =
                Some(self.rules.min_leg.max(offer.min_back.unwrap_or_default()));
            scope.filters.max_back = offer.max_back;
        }
        Ok((scope, details))
    }
}

impl Pick {
    /// Compare submitted identifiers and prices with a fresh, eligible cached quote.
    /// Event names, feed mappings and reported liquidity always come from SQLite.
    fn matches(&self, quote: &Leg) -> bool {
        self.fixture.id.len() <= MAX_FIXTURE_ID
            && self.selection.len() <= MAX_SELECTION_BYTES
            && football::valid_key(&self.fixture.league)
            && self.fixture.id == quote.fixture.id
            && self.fixture.league == quote.fixture.league
            && self.fixture.starts_at == quote.fixture.starts_at
            && self.selection == quote.selection
            && self.back == quote.back
            && self.lay == quote.lay
    }
}

/// Collect distinct fresh selections from the chosen feeds, reporting any input cap and newest fetch time.
/// Missing prices indicate expired or unverified quotes in the shared singles matcher.
fn load_quotes(
    db: &Connection,
    scope: &Search,
    input: &AccaRules,
) -> Result<(Vec<Leg>, bool, Option<DateTime<Utc>>)> {
    let now = Utc::now();
    let mut quotes = Vec::new();
    let mut seen = HashSet::new();
    let mut last_refreshed_at: Option<DateTime<Utc>> = None;
    let mut capped = false;
    for target in &scope.targets {
        let Some(saved) = cache::load(db, scope.source, &target.feed, now)? else {
            continue;
        };
        last_refreshed_at = Some(match last_refreshed_at {
            Some(prev) => prev.max(saved.snapshot.fetched_at),
            None => saved.snapshot.fetched_at,
        });
        if capped {
            continue;
        }
        for row in rank::candidates(&saved, scope, &target.league, &target.feed, now) {
            let Some(prices) = row.prices else {
                continue;
            };
            if (input.verified_only && row.available.is_none())
                || input
                    .max_leg_gap
                    .is_some_and(|max| gap(prices.back, prices.lay) > max)
            {
                continue;
            }
            let feed = &target.feed.back;
            if !seen.insert((feed, row.fixture.id.clone(), row.selection.clone())) {
                continue;
            }
            if quotes.len() == MAX_QUOTES {
                capped = true;
                break;
            }
            quotes.push(Leg {
                fixture: row.fixture,
                event: row.event,
                selection: row.selection,
                back: prices.back,
                lay: prices.lay,
                available: row.available,
                feed: feed.clone(),
                mapped_from: target.mapped_from.clone(),
            });
        }
    }
    Ok((quotes, capped, last_refreshed_at))
}

/// Use nine decimal places for inclusive gap boundaries, e.g. 2.05 minus 2.00.
fn gap(back: f64, lay: f64) -> f64 {
    ((back - lay).abs() * 1_000_000_000.0).round() / 1_000_000_000.0
}
