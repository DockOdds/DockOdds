use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use chrono_tz::Europe::London;
use serde::{Deserialize, Serialize};

use crate::{
    StartupResult,
    football::league_name,
    server::{App, Error, Result, Shared},
    settings::{self, Exchange, Source},
    store,
};

use super::{
    Board, Scope, Search,
    cache::{Feed, Snapshot},
    list,
    providers::{self, Budget},
    search,
};

pub struct Refresh {
    client: reqwest::Client,
    pending: Mutex<HashMap<String, Pending>>,
    pub guard: tokio::sync::Mutex<()>,
    odds_limit: u32,
    papi_limit: u32,
}

impl Refresh {
    pub fn new() -> StartupResult<Self> {
        Ok(Self {
            client: providers::client()?,
            pending: Mutex::default(),
            guard: tokio::sync::Mutex::new(()),
            odds_limit: limit("ODDS_MONTHLY_LIMIT", 500)?,
            papi_limit: limit("ODDSPAPI_MONTHLY_LIMIT", 250)?,
        })
    }

    fn budget<'a>(&self, app: &'a App, source: Source, key: &str) -> Budget<'a> {
        let limit = if source == Source::Oddspapi {
            self.papi_limit
        } else {
            self.odds_limit
        };
        Budget::new(&app.store, source, key, limit)
    }
}

fn limit(name: &str, default: u32) -> StartupResult<u32> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{name} must be a non-negative whole number.").into()),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(format!("{name} must be a non-negative whole number.").into()),
    }
}

struct Pending {
    scope: Scope,
    search: Search,
    key_id: String,
    previous: Option<DateTime<Utc>>,
    expires: Instant,
}

struct Target {
    search: Search,
    feed: Feed,
    key: String,
    fetched_at: Option<DateTime<Utc>>,
}

fn target(app: &App, scope: &Scope) -> Result<Target> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let search = search(app, &tx, scope)?;
    providers::estimate(search.source)?;
    if search
        .deadline
        .is_some_and(|due| due < Utc::now().with_timezone(&London).date_naive())
    {
        return Err(Error::bad("The to-do's deadline has passed."));
    }
    let feed = search
        .feed
        .clone()
        .ok_or_else(|| Error::bad("The provider has no feed for this bookmaker and league."))?;
    let key = settings::provider_key(app, search.source)?
        .ok_or_else(|| Error::bad("Add the provider key in Settings before refreshing."))?;
    let fetched_at =
        store::get::<Snapshot>(&tx, "odds", &feed.key)?.map(|snapshot| snapshot.fetched_at);
    Ok(Target {
        search,
        feed,
        key,
        fetched_at,
    })
}

#[derive(Serialize)]
pub struct Estimate {
    id: String,
    bookmaker: String,
    league: &'static str,
    exchange: Exchange,
    provider: Source,
    cost: u32,
    units: &'static str,
    remaining: Option<u32>,
    spent: u32,
    limit: u32,
}

pub async fn prepare(
    State(app): State<Shared>,
    Json(scope): Json<Scope>,
) -> Result<Json<Estimate>> {
    let target = target(&app, &scope)?;
    let (cost, units) = providers::estimate(target.search.source)?;
    let budget = app.refresh.budget(&app, target.search.source, &target.key);
    let usage = budget.read()?;
    let mut pending = app.refresh.pending.lock().unwrap();
    let now = Instant::now();
    pending.retain(|_, request| request.expires > now);
    if pending.len() >= 32 {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many refresh estimates are open. Try again shortly.",
        ));
    }
    let id = store::id();
    let estimate = Estimate {
        id: id.clone(),
        bookmaker: target.search.bookmaker.clone(),
        league: league_name(&target.search.league).unwrap_or("Football"),
        exchange: target.search.settings.exchange,
        provider: target.search.source,
        cost,
        units,
        remaining: usage.remaining,
        spent: usage.spent,
        limit: budget.limit,
    };
    pending.insert(
        id,
        Pending {
            scope,
            search: target.search,
            key_id: budget.id,
            previous: target.fetched_at,
            expires: now + Duration::from_secs(120),
        },
    );
    Ok(Json(estimate))
}

#[derive(Deserialize)]
pub struct Confirmation {
    id: String,
}

pub async fn confirm(
    State(app): State<Shared>,
    Json(confirmation): Json<Confirmation>,
) -> Result<Json<Board>> {
    let pending = app
        .refresh
        .pending
        .lock()
        .unwrap()
        .remove(&confirmation.id)
        .ok_or_else(|| {
            Error::bad("This estimate expired or was already used. Ask for a new one.")
        })?;
    let _guard = app.refresh.guard.lock().await;
    if pending.expires <= Instant::now() {
        return Err(Error::bad("This estimate expired. Ask for a new one."));
    }
    let target = target(&app, &pending.scope)?;
    let budget = app.refresh.budget(&app, target.search.source, &target.key);
    if target.search != pending.search || budget.id != pending.key_id {
        return Err(Error(
            StatusCode::CONFLICT,
            "The matching scope changed. Review a new estimate.",
        ));
    }
    let recent = target.fetched_at.is_some_and(|at| {
        let now = Utc::now();
        at <= now && (Some(at) != pending.previous || at > now - chrono::Duration::minutes(1))
    });
    if !recent {
        let (cost, _) = providers::estimate(target.search.source)?;
        if cost > budget.limit.saturating_sub(budget.read()?.spent) {
            return Err(Error::bad(
                "The app's monthly limit is too low for this refresh.",
            ));
        }
        let snapshot = providers::fetch(
            &app.refresh.client,
            &target.search,
            &target.feed,
            &target.key,
            &budget,
        )
        .await?;
        store::put(&app.store.open()?, "odds", &target.feed.key, &snapshot)?;
    }
    list(State(app.clone()), Json(pending.scope)).await
}
