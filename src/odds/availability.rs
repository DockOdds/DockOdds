//! ============================================================================
//! Module:      crate::odds::availability
//! Purpose:     Bookmaker feed coverage reporting and inline similar-odds linking.
//! Details:     Inspects unexpired SQLite odds snapshots to list bookmakers with
//!              current fixtures and updates `related_to` mappings safely.
//! ============================================================================

use std::collections::HashSet;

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
    football,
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

/// HTTP handler for `GET /api/books/availability`; counts unexpired fixtures per bookmaker.
pub async fn list(
    State(app): State<Shared>,
    Query(input): Query<League>,
) -> Result<Json<Coverage>> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let provider = settings::source(&app, &tx)?;
    check_league(&tx, provider, &input.league)?;
    let settings = settings::read(&tx)?;
    let exchange = settings
        .resolve_exchange_for_leagues(provider, std::slice::from_ref(&input.league))
        .map_or(settings.exchange, |(ex, _)| ex);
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
    #[serde(default)]
    league: Option<String>,
    #[serde(default)]
    sport: Option<String>,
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
        let provider = settings::source(&app, &tx)?;
        if provider != input.provider {
            return Err(Error(
                StatusCode::CONFLICT,
                "The odds provider changed. Reload the bookies list.",
            ));
        }
        let leagues = resolve_link_leagues(
            &tx,
            provider,
            input.league.as_deref(),
            input.sport.as_deref(),
        )?;
        let book = books::active(&tx, target)?;
        let source_book = books::active(&tx, &id)?;
        let settings = settings::read(&tx)?;
        let exchange = settings
            .resolve_exchange_for_leagues(provider, &leagues)
            .map_or(settings.exchange, |(ex, _)| ex);
        let now = Utc::now();
        let mut target_has_feed = false;
        let mut source_has_feed = false;
        let mut total_fixtures = 0usize;
        for league in &leagues {
            if Feed::for_book(provider, league, &source_book, exchange).is_some() {
                source_has_feed = true;
            }
            let (feed, fixtures) = available(&tx, provider, exchange, league, target, &book, now)?;
            target_has_feed |= feed;
            total_fixtures = total_fixtures.saturating_add(fixtures);
        }
        let allow_cold_direct_link = !source_has_feed
            && target_has_feed
            && !any_saved_fixtures(&tx, provider, exchange, &leagues, now)?;
        if total_fixtures == 0 && !allow_cold_direct_link {
            return Err(Error::bad(
                "Choose a bookmaker with current saved odds for this sport or league.",
            ));
        }
    }
    books::set_link(&tx, &id, input.related_to)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn resolve_link_leagues(
    db: &Connection,
    source: Source,
    league: Option<&str>,
    sport: Option<&str>,
) -> Result<Vec<String>> {
    if let Some(league) = league.map(str::trim).filter(|s| !s.is_empty()) {
        check_league(db, source, league)?;
        return Ok(vec![league.to_owned()]);
    }
    if let Some(sport_id) = sport.map(str::trim).filter(|s| !s.is_empty()) {
        let found = football::find_sport_for(db, source, sport_id)?
            .ok_or_else(|| Error::bad("Choose a configured sport."))?;
        return Ok(found.leagues.into_iter().map(|item| item.key).collect());
    }
    Err(Error::bad("Choose a supported sport or league."))
}

fn check_league(db: &Connection, source: Source, league: &str) -> Result<()> {
    if football::find_league_for(db, source, league)?.is_none() {
        return Err(Error::bad("Choose a supported sport league."));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SimilarBook {
    pub id: String,
    pub name: String,
    pub fixtures: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SimilarExchange {
    pub id: Exchange,
    pub name: &'static str,
    pub fixtures: usize,
}

pub fn similar_exchange_candidates(
    db: &Connection,
    source: Source,
    leagues: &[String],
    book_id: &str,
    book: &Book,
    current_exchange: Exchange,
    now: DateTime<Utc>,
) -> Result<Vec<SimilarExchange>> {
    let mut candidates = Vec::new();
    for &exchange in Exchange::ALL {
        let supported = if leagues.is_empty() {
            exchange.provider_key(source).is_some()
        } else {
            leagues
                .iter()
                .any(|league| exchange.provider_key_for_league(source, league).is_some())
        };
        if exchange == current_exchange || !supported {
            continue;
        }
        let mut seen_feeds = HashSet::new();
        let mut total_fixtures = 0usize;
        for league in leagues {
            let Some((feed, _)) = Feed::resolve(db, source, league, book_id, book, exchange)? else {
                continue;
            };
            if !seen_feeds.insert(feed.key.clone()) {
                continue;
            }
            let fixtures = cache::load(db, source, &feed, now)?
                .map_or(0, |saved| rank::current_back_fixtures(&saved, league, &feed, now));
            total_fixtures = total_fixtures.saturating_add(fixtures);
        }
        candidates.push(SimilarExchange {
            id: exchange,
            name: exchange.name(),
            fixtures: total_fixtures,
        });
    }
    candidates.sort_by(|a, b| b.fixtures.cmp(&a.fixtures).then_with(|| a.name.cmp(b.name)));
    Ok(candidates)
}

pub fn similar_candidates_for_leagues(
    db: &Connection,
    source: Source,
    exchange: Exchange,
    leagues: &[String],
    book_id: &str,
    include_direct_feeds: bool,
    now: DateTime<Utc>,
) -> Result<Vec<SimilarBook>> {
    let mut candidates = Vec::new();
    let mut direct_fallbacks = Vec::new();
    for row in books::visible(db)? {
        if row.id == book_id {
            continue;
        }
        if books::check_link_cycle(db, book_id, Some(&row.id)).is_err() {
            continue;
        }
        let mut seen_feeds = HashSet::new();
        let mut total_fixtures = 0usize;
        let mut has_direct_feed = false;
        for league in leagues {
            if include_direct_feeds
                && Feed::for_book(source, league, &row.value, exchange).is_some()
            {
                has_direct_feed = true;
            }
            let Some((feed, _)) =
                Feed::resolve(db, source, league, &row.id, &row.value, exchange)?
            else {
                continue;
            };
            if !seen_feeds.insert(feed.key.clone()) {
                continue;
            }
            let fixtures = cache::load(db, source, &feed, now)?
                .map_or(0, |saved| rank::current_back_fixtures(&saved, league, &feed, now));
            total_fixtures = total_fixtures.saturating_add(fixtures);
        }
        if total_fixtures > 0 {
            candidates.push(SimilarBook {
                id: row.id,
                name: row.value.name,
                fixtures: total_fixtures,
            });
        } else if include_direct_feeds && has_direct_feed {
            direct_fallbacks.push(SimilarBook {
                id: row.id,
                name: row.value.name,
                fixtures: 0,
            });
        }
    }
    let mut list = if candidates.is_empty() {
        direct_fallbacks
    } else {
        candidates
    };
    list.sort_by(|a, b| {
        b.fixtures
            .cmp(&a.fixtures)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(list)
}

fn any_saved_fixtures(
    db: &Connection,
    source: Source,
    exchange: Exchange,
    leagues: &[String],
    now: DateTime<Utc>,
) -> Result<bool> {
    for row in books::visible(db)? {
        for league in leagues {
            let (_, fixtures) = available(db, source, exchange, league, &row.id, &row.value, now)?;
            if fixtures > 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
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
        .map_or(0, |saved| rank::current_back_fixtures(&saved, league, &feed, now));
    Ok((true, fixtures))
}
