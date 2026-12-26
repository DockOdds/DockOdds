//! ============================================================================
//! Module:      crate::odds::refresh
//! Purpose:     Confirmed paid odds refresh, quota reporting, and replay guard.
//! Details:     Prepares bounded cost estimates before any provider request,
//!              consumes single-use confirmation IDs atomically, and reports
//!              local SQLite API usage without network calls.
//! ============================================================================

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Datelike, Utc};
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
    providers::{self, Budget, QuotaPeriod},
    search,
};

pub struct Refresh {
    client: reqwest::Client,
    pending: Mutex<HashMap<String, Pending>>,
    pub guard: tokio::sync::Mutex<()>,
    odds_limit: u32,
    papi_limit: u32,
    propline_limit: u32,
}

#[derive(Serialize)]
pub struct ApiUsage {
    pub provider: Source,
    pub period: QuotaPeriod,
    pub active: bool,
    pub spent: u32,
    pub limit: u32,
    pub remaining: Option<u32>,
    pub checked_at: Option<DateTime<Utc>>,
    pub last_refreshed_at: Option<DateTime<Utc>>,
    pub resets_on: String,
}

pub fn next_quota_reset() -> String {
    let today = Utc::now().date_naive();
    let (year, month) = if today.month() == 12 {
        (today.year() + 1, 1)
    } else {
        (today.year(), today.month() + 1)
    };
    format!("{year:04}-{month:02}-01")
}

/// Returns the next UTC midnight reset date (`YYYY-MM-DD`) for daily-capped providers.
pub fn next_daily_reset() -> String {
    let today = Utc::now().date_naive();
    let next = today.succ_opt().unwrap_or(today);
    next.format("%Y-%m-%d").to_string()
}

fn latest_fetch(db: &rusqlite::Connection, source: Source) -> Result<Option<DateTime<Utc>>> {
    let sql = match source {
        Source::Oddspapi => {
            "SELECT MAX(json_extract(value, '$.fetched_at')) FROM records WHERE kind='odds' AND id LIKE 'oddspapi/%'"
        }
        Source::PropLine => {
            "SELECT MAX(json_extract(value, '$.fetched_at')) FROM records WHERE kind='odds' AND id LIKE 'propline/%'"
        }
        Source::TheOddsApi => {
            "SELECT MAX(json_extract(value, '$.fetched_at')) FROM records WHERE kind='odds' AND id NOT LIKE 'oddspapi/%' AND id NOT LIKE 'propline/%'"
        }
        Source::Manual => return Ok(None),
    };
    let raw: Option<String> = db.query_row(sql, [], |row| row.get(0))?;
    Ok(raw
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|at| at.with_timezone(&Utc)))
}

impl Refresh {
    pub fn new() -> StartupResult<Self> {
        Ok(Self {
            client: providers::client()?,
            pending: Mutex::default(),
            guard: tokio::sync::Mutex::new(()),
            odds_limit: limit("ODDS_MONTHLY_LIMIT", 500)?,
            papi_limit: limit("ODDSPAPI_MONTHLY_LIMIT", 250)?,
            propline_limit: limit_with_fallback(
                "PROPLINE_DAILY_LIMIT",
                "PROPLINE_MONTHLY_LIMIT",
                1000,
            )?,
        })
    }

    /// Returns the shared outbound HTTP client configured with timeouts and no redirects.
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Acquires the pending confirmation map mutex, recovering gracefully if poisoned.
    fn lock_pending(&self) -> MutexGuard<'_, HashMap<String, Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the effective monthly request/credit cap for `source`, honouring saved UI overrides.
    pub fn effective_limit(&self, db: &rusqlite::Connection, source: Source) -> Result<u32> {
        let saved = settings::read(db)?;
        let override_limit = match source {
            Source::TheOddsApi => saved.odds_monthly_limit,
            Source::Oddspapi => saved.oddspapi_monthly_limit,
            Source::PropLine => saved.propline_daily_limit,
            Source::Manual => None,
        };
        Ok(override_limit.unwrap_or_else(|| self.limit_for(source)))
    }

    /// Returns the environment-configured fallback monthly request/credit cap for `source`.
    pub fn limit_for(&self, source: Source) -> u32 {
        match source {
            Source::Oddspapi => self.papi_limit,
            Source::PropLine => self.propline_limit,
            Source::TheOddsApi | Source::Manual => self.odds_limit,
        }
    }

    fn budget<'a>(&self, app: &'a App, source: Source, key: &str, limit: u32) -> Budget<'a> {
        Budget::new(&app.store, source, key, limit)
    }

    /// Reports monthly app usage, remaining provider balance, and reset dates for configured APIs.
    pub fn usage(
        &self,
        app: &App,
        db: &rusqlite::Connection,
        active: Source,
    ) -> Result<Vec<ApiUsage>> {
        let monthly_reset = next_quota_reset();
        let daily_reset = next_daily_reset();
        let mut items = Vec::new();
        for source in [Source::TheOddsApi, Source::Oddspapi, Source::PropLine] {
            let Some(key) = settings::provider_key(app, source)? else {
                continue;
            };
            let cap = self.effective_limit(db, source)?;
            let budget = self.budget(app, source, &key, cap);
            let quota = budget.read()?;
            let fetched = latest_fetch(db, source)?;
            let last_refreshed_at = match (fetched, quota.checked_at) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            let period = QuotaPeriod::for_source(source);
            let resets_on = match period {
                QuotaPeriod::Daily => daily_reset.clone(),
                QuotaPeriod::Monthly => monthly_reset.clone(),
            };
            items.push(ApiUsage {
                provider: source,
                period,
                active: source == active,
                spent: quota.spent,
                limit: budget.limit,
                remaining: quota.remaining,
                checked_at: quota.checked_at,
                last_refreshed_at,
                resets_on,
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

fn limit_with_fallback(primary: &str, fallback: &str, default: u32) -> StartupResult<u32> {
    match std::env::var(primary) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{primary} must be a non-negative whole number.").into()),
        Err(std::env::VarError::NotPresent) => limit(fallback, default),
        Err(_) => Err(format!("{primary} must be a non-negative whole number.").into()),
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
    period: QuotaPeriod,
    cost: u32,
    units: &'static str,
    remaining: Option<u32>,
    spent: u32,
    limit: u32,
}

/// HTTP handler for `POST /api/matches/refresh`; prepares a single-use cost estimate.
pub async fn prepare(
    State(app): State<Shared>,
    Json(scope): Json<Scope>,
) -> Result<Json<Estimate>> {
    let target = target(&app, &scope)?;
    let (unit_cost, units) = providers::estimate(target.search.source)?;
    let cost = unit_cost.saturating_mul(u32::try_from(target.targets.len()).unwrap_or(1));
    let cap = app
        .refresh
        .effective_limit(&app.store.open()?, target.search.source)?;
    let budget = app.refresh.budget(&app, target.search.source, &target.key, cap);
    let usage = budget.read()?;
    let mut pending = app.refresh.lock_pending();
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
        period: QuotaPeriod::for_source(target.search.source),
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

/// HTTP handler for `POST /api/matches/refresh/confirm`; executes one confirmed paid refresh.
pub async fn confirm(
    State(app): State<Shared>,
    Json(confirmation): Json<Confirmation>,
) -> Result<Json<Board>> {
    let pending = app
        .refresh
        .lock_pending()
        .remove(&confirmation.id)
        .ok_or_else(|| {
            Error::bad("This estimate expired or was already used. Ask for a new one.")
        })?;
    let _guard = app.refresh.guard.lock().await;
    if pending.expires <= Instant::now() {
        return Err(Error::bad("This estimate expired. Ask for a new one."));
    }
    let target = target(&app, &pending.scope)?;
    let cap = app
        .refresh
        .effective_limit(&app.store.open()?, target.search.source)?;
    let budget = app.refresh.budget(&app, target.search.source, &target.key, cap);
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
                match QuotaPeriod::for_source(target.search.source) {
                    QuotaPeriod::Daily => "The app's daily limit is too low for this refresh.",
                    QuotaPeriod::Monthly => "The app's monthly limit is too low for this refresh.",
                },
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
