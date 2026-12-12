pub mod availability;
pub mod cache;
mod providers;
mod rank;
pub mod refresh;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Europe::London;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    books,
    calculator::Mode,
    football::league_name,
    server::{App, Error, Result, Shared},
    settings::{self, Settings, Source, valid_stake},
    store,
    tasks::{self, Filters},
};
use cache::Feed;
use rank::Match;

#[derive(Clone, Debug, Deserialize)]
pub struct Scope {
    book: Option<String>,
    league: Option<String>,
    task_id: Option<String>,
    stake: Option<f64>,
    mode: Option<Mode>,
    #[serde(default)]
    stake_returned: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Search {
    book_id: String,
    bookmaker: String,
    league: String,
    settings: Settings,
    source: Source,
    feed: Option<Feed>,
    mapped_from: Option<String>,
    mode: Mode,
    stake: f64,
    stake_returned: bool,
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
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            hours: 168,
            qualifying: Filters::default(),
            freebet: Filters::default(),
        }
    }
}

fn search(app: &App, db: &Connection, input: &Scope) -> Result<Search> {
    let settings = settings::read(db)?;
    let source = settings::source(app, db)?;
    let task = input
        .task_id
        .as_deref()
        .map(|id| tasks::find(db, id))
        .transpose()?;
    if let Some(task) = &task {
        validate_task_scope(task, input)?;
    }
    let task_info = task.as_ref().map(|details| &details.task);
    let book_id = task_info
        .map(|task| &task.book)
        .or(input.book.as_ref())
        .ok_or_else(|| Error::bad("Choose a bookmaker."))?;
    let league = task_info
        .and_then(|task| task.plan.league.as_ref())
        .or(input.league.as_ref())
        .ok_or_else(|| Error::bad("Choose a football league."))?;
    if league_name(league).is_none() {
        return Err(Error::bad("Choose a supported football league."));
    }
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
    let stake_returned =
        task_info.map_or(input.stake_returned, |task| task.plan.free_stake_returned);
    let placement = store::get::<Placement>(db, "settings", "placement")?.unwrap_or_default();
    let preferred = if mode == Mode::Freebet {
        placement.freebet
    } else {
        placement.qualifying
    };
    let (feed, mapped_from) = match Feed::resolve(db, source, league, book_id, &book, settings.exchange)? {
        Some((feed, mapped_from)) => (Some(feed), mapped_from),
        None => (None, None),
    };
    Ok(Search {
        book_id: book_id.clone(),
        bookmaker: book.name,
        league: league.clone(),
        source,
        mode,
        settings,
        feed,
        mapped_from,
        stake,
        stake_returned: mode == Mode::Freebet && stake_returned,
        deadline: task.as_ref().and_then(tasks::Details::deadline),
        filters: task_info.map_or(preferred, |task| {
            apply_placement(task.plan.filters, preferred)
        }),
        hours: placement.hours.clamp(1, 168),
    })
}

fn validate_task_scope(task: &tasks::Details, input: &Scope) -> Result<()> {
    task.require_single()?;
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
            .zip(input.league.as_ref())
            .is_some_and(|(required, picked)| required != picked)
    {
        return Err(Error::bad(
            "Choose the bookmaker and league from the to-do.",
        ));
    }
    Ok(())
}

fn apply_placement(mut required: Filters, preferred: Filters) -> Filters {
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
pub struct Board {
    provider: Source,
    feed_linked: bool,
    mapped_from: Option<String>,
    provider_configured: bool,
    deadline_passed: bool,
    similar_books: Vec<availability::SimilarBook>,
    matches: Vec<Match>,
}

fn board(app: &App, db: &Connection, search: &Search, now: DateTime<Utc>) -> Result<Board> {
    let matches = match &search.feed {
        Some(feed) => cache::load(db, search.source, feed, now)?
            .map_or_else(Vec::new, |saved| rank::rank(&saved, search, feed, now)),
        None => Vec::new(),
    };
    let deadline_passed = search
        .deadline
        .is_some_and(|due| due < now.with_timezone(&London).date_naive());
    let similar_books =
        if search.feed.is_none() && search.source != Source::Manual && !deadline_passed {
            availability::similar_candidates(
                db,
                search.source,
                search.settings.exchange,
                &search.league,
                &search.book_id,
                now,
            )?
        } else {
            Vec::new()
        };
    Ok(Board {
        provider: search.source,
        feed_linked: search.feed.is_some(),
        mapped_from: search.mapped_from.clone(),
        provider_configured: settings::provider_key(app, search.source)?.is_some(),
        deadline_passed,
        similar_books,
        matches,
    })
}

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

pub async fn select(
    State(app): State<Shared>,
    Json(input): Json<Selection>,
) -> Result<Json<Match>> {
    let list = list(State(app), Json(input.scope)).await?.0;
    let selected = list
        .matches
        .into_iter()
        .find(|row| row.fixture.id == input.event_id && row.selection == input.selection)
        .ok_or(Error(
            StatusCode::CONFLICT,
            "That selection changed. Compare the saved matches again.",
        ))?;
    Ok(Json(selected))
}
