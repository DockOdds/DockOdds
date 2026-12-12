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
    server::{App, Error, Result, Shared},
    settings::{self, Exchange, Source},
    store,
};

use super::{
    Board, FeedTarget, Scope, Search,
    cache::Snapshot,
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

#[derive(Serialize)]
pub struct ApiUsage {
    pub provider: Source,
    pub active: bool,
    pub spent: u32,
    pub limit: u32,
    pub remaining: Option<u32>,
    pub checked_at: Option<DateTime<Utc>>,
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

    pub fn usage(&self, app: &App, active: Source) -> Result<Vec<ApiUsage>> {
        let mut items = Vec::new();
        for source in [Source::TheOddsApi, Source::Oddspapi] {
            let Some(key) = settings::provider_key(app, source)? else {
                continue;
            };
            let budget = self.budget(app, source, &key);
            let quota = budget.read()?;
            items.push(ApiUsage {
                provider: source,
                active: source == active,
                spent: quota.spent,
                limit: budget.limit,
                remaining: quota.remaining,
                checked_at: quota.checked_at,
            });
        }
        items.sort_by_key(|item| !item.active);
        Ok(items)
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
    previous: Vec<Option<DateTime<Utc>>>,
    expires: Instant,
}

struct Target {
    search: Search,
    targets: Vec<FeedTarget>,
    key: String,
    fetched_at: Vec<Option<DateTime<Utc>>>,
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
    if search.resolved_exchange.is_none() {
        return Err(Error::bad(
            "The provider has no feed for this lay exchange. Choose a matched exchange first.",
        ));
    }
    if search.targets.is_empty() {
        return Err(Error::bad(
            "The provider has no feed for this bookmaker and sport/league.",
        ));
    }
    let key = settings::provider_key(app, search.source)?
        .ok_or_else(|| Error::bad("Add the provider key in Settings before refreshing."))?;
    let targets = search.targets.clone();
    let fetched_at = targets
        .iter()
        .map(|item| {
            Ok(store::get::<Snapshot>(&tx, "odds", &item.feed.key)?
                .map(|snapshot| snapshot.fetched_at))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Target {
        search,
        targets,
        key,
        fetched_at,
    })
}

#[derive(Serialize)]
pub struct Estimate {
    id: String,
    bookmaker: String,
    league: String,
    exchange: Exchange,
    mapped_exchange: Option<&'static str>,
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
    let (unit_cost, units) = providers::estimate(target.search.source)?;
    let cost = unit_cost.saturating_mul(u32::try_from(target.targets.len()).unwrap_or(1));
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
        league: target.search.scope_label.clone(),
        exchange: target.search.settings.exchange,
        mapped_exchange: target.search.mapped_exchange,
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
    let (unit_cost, _) = providers::estimate(target.search.source)?;
    for (idx, item) in target.targets.iter().enumerate() {
        let fetched = target.fetched_at.get(idx).copied().flatten();
        let previous = pending.previous.get(idx).copied().flatten();
        let recent = fetched.is_some_and(|at| {
            let now = Utc::now();
            at <= now && (Some(at) != previous || at > now - chrono::Duration::minutes(1))
        });
        if recent {
            continue;
        }
        if unit_cost > budget.limit.saturating_sub(budget.read()?.spent) {
            return Err(Error::bad(
                "The app's monthly limit is too low for this refresh.",
            ));
        }
        let snapshot = providers::fetch(
            &app.refresh.client,
            &target.search,
            &item.league,
            &item.feed,
            &target.key,
            &budget,
        )
        .await?;
        store::put(&app.store.open()?, "odds", &item.feed.key, &snapshot)?;
    }
    list(State(app.clone()), Json(pending.scope)).await
}
