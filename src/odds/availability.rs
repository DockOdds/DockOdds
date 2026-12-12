use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books::{self, Book},
    football::league_name,
    server::{Error, Result, Shared},
    settings::{self, Exchange, Source},
};

use super::{
    cache::{self, Feed},
    rank,
};

#[derive(Deserialize)]
pub struct League {
    league: String,
}

#[derive(Serialize)]
pub struct Availability {
    book: String,
    feed: bool,
    fixtures: usize,
}

#[derive(Serialize)]
pub struct Coverage {
    provider: Source,
    books: Vec<Availability>,
}

pub async fn list(
    State(app): State<Shared>,
    Query(input): Query<League>,
) -> Result<Json<Coverage>> {
    check_league(&input.league)?;
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let provider = settings::source(&app, &tx)?;
    let exchange = settings::read(&tx)?.exchange;
    let now = Utc::now();
    let books = books::visible(&tx)?
        .into_iter()
        .map(|row| {
            let (feed, fixtures) =
                available(&tx, provider, exchange, &input.league, &row.id, &row.value, now)?;
            Ok(Availability {
                book: row.id,
                feed,
                fixtures,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Json(Coverage { provider, books }))
}

#[derive(Deserialize)]
pub struct Link {
    related_to: Option<String>,
    league: String,
    provider: Source,
}

pub async fn link(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<Link>,
) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(target) = &input.related_to {
        check_league(&input.league)?;
        let provider = settings::source(&app, &tx)?;
        if provider != input.provider {
            return Err(Error(
                StatusCode::CONFLICT,
                "The odds provider changed. Reload the bookies list.",
            ));
        }
        let book = books::active(&tx, target)?;
        let exchange = settings::read(&tx)?.exchange;
        let (_, fixtures) = available(&tx, provider, exchange, &input.league, target, &book, Utc::now())?;
        if fixtures == 0 {
            return Err(Error::bad(
                "Choose a bookmaker with current saved odds for this league.",
            ));
        }
    }
    books::set_link(&tx, &id, input.related_to)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn check_league(league: &str) -> Result<()> {
    if league_name(league).is_none() {
        return Err(Error::bad("Choose a supported football league."));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SimilarBook {
    pub id: String,
    pub name: String,
    pub fixtures: usize,
}

pub fn similar_candidates(
    db: &Connection,
    source: Source,
    exchange: Exchange,
    league: &str,
    book_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<SimilarBook>> {
    let mut candidates = Vec::new();
    for row in books::visible(db)? {
        if row.id == book_id {
            continue;
        }
        if books::check_link_cycle(db, book_id, Some(&row.id)).is_err() {
            continue;
        }
        let (_, fixtures) = available(db, source, exchange, league, &row.id, &row.value, now)?;
        if fixtures > 0 {
            candidates.push(SimilarBook {
                id: row.id,
                name: row.value.name,
                fixtures,
            });
        }
    }
    candidates.sort_by(|a, b| {
        b.fixtures
            .cmp(&a.fixtures)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(candidates)
}

fn available(
    db: &Connection,
    source: Source,
    exchange: Exchange,
    league: &str,
    book_id: &str,
    book: &Book,
    now: DateTime<Utc>,
) -> Result<(bool, usize)> {
    let Some((feed, _)) = Feed::resolve(db, source, league, book_id, book, exchange)? else {
        return Ok((false, 0));
    };
    let fixtures = cache::load(db, source, &feed, now)?
        .map_or(0, |saved| rank::current_back_fixtures(&saved, &feed, now));
    Ok((true, fixtures))
}
