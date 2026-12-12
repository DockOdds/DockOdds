use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    secrets::valid_provider_key,
    server::{App, Error, Result, Shared},
    store,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    TheOddsApi,
    Oddspapi,
    Manual,
}

impl Source {
    pub fn key_name(self) -> Option<&'static str> {
        match self {
            Self::TheOddsApi => Some("odds-api-key"),
            Self::Oddspapi => Some("oddspapi-api-key"),
            Self::Manual => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exchange {
    #[default]
    Smarkets,
    BetfairExUk,
    Matchbook,
}

impl Exchange {
    pub const ALL: &'static [Self] = &[Self::Smarkets, Self::BetfairExUk, Self::Matchbook];

    pub fn key(self) -> &'static str {
        match self {
            Self::Smarkets => "smarkets",
            Self::BetfairExUk => "betfair_ex_uk",
            Self::Matchbook => "matchbook",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Smarkets => "Smarkets",
            Self::BetfairExUk => "Betfair Exchange",
            Self::Matchbook => "Matchbook",
        }
    }

    pub fn provider_key(self, source: Source) -> Option<&'static str> {
        match (source, self) {
            (Source::TheOddsApi, _) => Some(self.key()),
            (Source::Oddspapi, Self::BetfairExUk) => Some("betfair-ex"),
            (Source::Oddspapi, Self::Matchbook) => Some("matchbook"),
            (Source::Oddspapi, Self::Smarkets) => None,
            (Source::Manual, _) => None,
        }
    }

    fn default_commission(self) -> f64 {
        match self {
            Self::Smarkets => 2.0,
            Self::BetfairExUk => 5.0,
            Self::Matchbook => 2.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Settings {
    pub exchange: Exchange,
    pub commission: f64,
    pub stake: f64,
    #[serde(default)]
    pub share_linked_blocks: bool,
    #[serde(default)]
    pub matched_exchange: Option<Exchange>,
}

impl Settings {
    pub fn resolve_exchange(self, source: Source) -> Option<(Exchange, Option<&'static str>)> {
        if self.exchange.provider_key(source).is_some() {
            return Some((self.exchange, None));
        }
        let matched = self.matched_exchange.filter(|&other| other != self.exchange)?;
        matched
            .provider_key(source)
            .map(|_| (matched, Some(matched.name())))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            exchange: Exchange::Smarkets,
            commission: 2.0,
            stake: 10.0,
            share_linked_blocks: false,
            matched_exchange: None,
        }
    }
}

pub fn valid_stake(stake: f64) -> bool {
    0.0 < stake && stake <= 10_000.0
}

pub fn read(db: &Connection) -> Result<Settings> {
    Ok(store::get(db, "settings", "default")?.unwrap_or_default())
}

pub fn source(app: &App, db: &Connection) -> Result<Source> {
    #[derive(Deserialize)]
    struct Preferences {
        provider: Source,
    }
    if let Some(preferences) = store::get::<Preferences>(db, "settings", "football")? {
        return Ok(preferences.provider);
    }
    if provider_key(app, Source::TheOddsApi)?.is_none()
        && provider_key(app, Source::Oddspapi)?.is_some()
    {
        return Ok(Source::Oddspapi);
    }
    Ok(Source::TheOddsApi)
}

pub fn provider_key(app: &App, provider: Source) -> Result<Option<String>> {
    match provider.key_name() {
        Some(name) => Ok(app.secrets.get(name)?),
        None => Ok(None),
    }
}

fn commission(db: &Connection, value: Settings, exchange: Exchange) -> Result<f64> {
    if exchange == value.exchange {
        return Ok(value.commission);
    }
    Ok(store::get(db, "commission", exchange.key())?.unwrap_or(exchange.default_commission()))
}

pub async fn show(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let value = read(&db)?;
    let sports = crate::football::list(&db)?;
    let leagues = crate::football::enabled_leagues(&db)?;
    let provider = source(&app, &db)?;
    let api_usage = app.refresh.usage(&app, &db, provider)?;
    Ok(Json(json!({
        "value": value,
        "sports": sports,
        "leagues": leagues,
        "provider": provider,
        "commission_rates": {
            "smarkets": commission(&db, value, Exchange::Smarkets)?,
            "betfair_ex_uk": commission(&db, value, Exchange::BetfairExUk)?,
            "matchbook": commission(&db, value, Exchange::Matchbook)?,
        },
        "keys": {
            "the_odds_api": provider_key(&app, Source::TheOddsApi)?.is_some(),
            "oddspapi": provider_key(&app, Source::Oddspapi)?.is_some(),
        },
        "quota_resets_on": crate::odds::refresh::next_quota_reset(),
        "api_limits": {
            "the_odds_api": app.refresh.limit_for(Source::TheOddsApi),
            "oddspapi": app.refresh.limit_for(Source::Oddspapi),
        },
        "api_usage": api_usage
    })))
}

#[derive(Deserialize)]
pub struct SportsUpdate {
    sports: Vec<crate::football::Sport>,
}

pub async fn save_sports(
    State(app): State<Shared>,
    Json(input): Json<SportsUpdate>,
) -> Result<Json<Vec<crate::football::Sport>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved = crate::football::save(&tx, input.sports)?;
    tx.commit()?;
    Ok(Json(saved))
}

pub async fn reset_sports(State(app): State<Shared>) -> Result<Json<Vec<crate::football::Sport>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let defaults = crate::football::defaults();
    let saved = crate::football::save(&tx, defaults)?;
    tx.commit()?;
    Ok(Json(saved))
}

#[derive(Deserialize)]
pub struct Update {
    value: Settings,
    provider: Source,
}

pub async fn save(State(app): State<Shared>, Json(update): Json<Update>) -> Result<StatusCode> {
    let mut value = update.value;
    if value.matched_exchange == Some(value.exchange) {
        value.matched_exchange = None;
    }
    if !valid_stake(value.stake) || !(0.0..100.0).contains(&value.commission) {
        return Err(Error::bad(
            "Enter a positive stake and an exchange commission below 100%.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = read(&tx)?;
    store::put(
        &tx,
        "commission",
        previous.exchange.key(),
        &previous.commission,
    )?;
    store::put(&tx, "commission", value.exchange.key(), &value.commission)?;
    store::put(&tx, "settings", "default", &value)?;
    let mut football = store::get::<Value>(&tx, "settings", "football")?.unwrap_or_else(
        || json!({ "book": "", "league": "soccer_epl", "mode": "qualifying", "cheap_api": true }),
    );
    football["provider"] = json!(update.provider);
    store::put(&tx, "settings", "football", &football)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct MatchedExchangeInput {
    matched_exchange: Option<Exchange>,
}

pub async fn save_matched_exchange(
    State(app): State<Shared>,
    Json(input): Json<MatchedExchangeInput>,
) -> Result<StatusCode> {
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut value = read(&tx)?;
    value.matched_exchange = input
        .matched_exchange
        .filter(|&matched| matched != value.exchange);
    store::put(&tx, "settings", "default", &value)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct KeyInput {
    key: String,
}

pub async fn save_key(
    State(app): State<Shared>,
    Path(source): Path<Source>,
    Json(input): Json<KeyInput>,
) -> Result<StatusCode> {
    let name = source
        .key_name()
        .ok_or_else(|| Error::bad("Choose an odds provider."))?;
    let key = input.key.trim();
    if !valid_provider_key(key) {
        return Err(Error::bad(
            "Enter a key of up to 4096 characters without spaces.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    app.secrets.save(name, Some(key))?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_key(
    State(app): State<Shared>,
    Path(source): Path<Source>,
) -> Result<StatusCode> {
    let name = source
        .key_name()
        .ok_or_else(|| Error::bad("Choose an odds provider."))?;
    let _guard = app.refresh.guard.lock().await;
    app.secrets.save(name, None)?;
    Ok(StatusCode::NO_CONTENT)
}
