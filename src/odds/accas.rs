//! ============================================================================
//! Module:      crate::odds::accas
//! Purpose:     Find accumulators using the existing saved singles markets.
//! Details:     Read a single SQLite snapshot, check each leg independently and
//!              release the transaction before comparing combinations.
//! ============================================================================

mod combinations;

use std::collections::HashSet;

use axum::{Json, extract::State, http::StatusCode};
use chrono::Utc;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    football,
    ledger::Fixture,
    server::{Error, Result, Shared},
    settings::{MAX_MAX_MATCHES, MAX_ODDS_BOUND, MIN_MAX_MATCHES},
};

use super::{Scope, Search, cache, rank, search};
use combinations::Acca;

const MIN_LEGS: usize = 2;
const MAX_LEGS: usize = 6;
const MAX_QUOTES: usize = 1_024;
const MAX_BOOK_ID: usize = 100;
const MIN_ODDS: f64 = 1.0;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    book: String,
    sport: Option<String>,
    league: Option<String>,
    stake: Option<f64>,
    legs: usize,
    #[serde(default = "minimum")]
    min_leg: f64,
    #[serde(default = "minimum")]
    min_combined: f64,
    max_leg_gap: Option<f64>,
    max_gap: Option<f64>,
    #[serde(default)]
    verified_only: bool,
}

#[derive(Serialize)]
pub struct Board {
    accas: Vec<Acca>,
    fixtures: usize,
    limited: bool,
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

/// Compare saved odds for a standalone accumulator search.
///
/// Returns ranked comparisons or a validation, storage or worker error.
/// A product of single lay prices is never sent to the singles calculator.
pub async fn list(State(app): State<Shared>, Json(input): Json<Request>) -> Result<Json<Board>> {
    input.validate()?;
    tokio::task::spawn_blocking(move || {
        let mut db = app.store.open()?;
        let tx = db.transaction()?;
        let mut scope = search(&app, &tx, &input.scope())?;
        if scope.targets.is_empty() {
            return Err(Error::bad(
                "No linked feed for this bookmaker and exchange in this search.",
            ));
        }
        // Accas have their own odds range. Keep the saved liability and depth checks.
        scope.filters.min_back = Some(input.min_leg);
        scope.filters.max_back = None;
        let (quotes, capped) = load_quotes(&tx, &scope, &input)?;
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
        let (accas, limited) = combinations::closest(quotes, &input, usize::from(limit));
        Ok(Json(Board {
            accas,
            fixtures,
            limited: limited || capped,
            mapped_exchange: scope.mapped_exchange,
        }))
    })
    .await
    .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Acca search failed."))?
}

/// Supply the inclusive lower filter bound when omitted from a request.
fn minimum() -> f64 {
    MIN_ODDS
}

impl Request {
    /// Reject invalid identifiers, leg counts and price limits before opening the cache.
    fn validate(&self) -> Result<()> {
        if !(1..=MAX_BOOK_ID).contains(&self.book.len())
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
        if !(MIN_LEGS..=MAX_LEGS).contains(&self.legs) {
            return Err(Error::bad("Choose between 2 and 6 legs."));
        }
        if !(MIN_ODDS..=MAX_ODDS_BOUND).contains(&self.min_leg)
            || !(MIN_ODDS..=MAX_ODDS_BOUND).contains(&self.min_combined)
        {
            return Err(Error::bad("Minimum odds must be between 1 and 10,000."));
        }
        for gap in [self.max_leg_gap, self.max_gap].into_iter().flatten() {
            if !(0.0..=MAX_ODDS_BOUND).contains(&gap) {
                return Err(Error::bad("Maximum gaps must be between 0 and 10,000."));
            }
        }
        Ok(())
    }

    /// Use the saved search window and qualifying stake for individual depth checks.
    fn scope(&self) -> Scope {
        Scope {
            book: Some(self.book.clone()),
            sport: self.sport.clone(),
            league: self.league.clone(),
            next_3_days: true,
            task_id: None,
            stake: self.stake,
            mode: None,
            stake_returned: false,
        }
    }
}

/// Collect distinct fresh selections from the chosen feeds, reporting any input cap.
/// Missing prices indicate expired or unverified quotes in the shared singles matcher.
fn load_quotes(db: &Connection, scope: &Search, input: &Request) -> Result<(Vec<Leg>, bool)> {
    let now = Utc::now();
    let mut quotes = Vec::new();
    let mut seen = HashSet::new();
    for target in &scope.targets {
        let Some(saved) = cache::load(db, scope.source, &target.feed, now)? else {
            continue;
        };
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
                return Ok((quotes, true));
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
    Ok((quotes, false))
}

/// Use nine decimal places for inclusive gap boundaries, e.g. 2.05 minus 2.00.
fn gap(back: f64, lay: f64) -> f64 {
    ((back - lay).abs() * 1_000_000_000.0).round() / 1_000_000_000.0
}
