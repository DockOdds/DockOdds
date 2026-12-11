pub mod review;
mod rounding;

pub use rounding::repair_open_estimates;

use std::collections::BTreeMap;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books,
    calculator::{Calculation, Mode, Prices, calculate, pence},
    football::league_name,
    server::{Error, Result, Shared},
    settings::Exchange,
    store::{self, Row},
    tasks,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Fixture {
    pub id: String,
    pub league: String,
    pub starts_at: DateTime<Utc>,
}

#[derive(Deserialize, Serialize)]
pub struct Bet {
    book: String,
    event: String,
    selection: String,
    mode: Mode,
    logged_at: DateTime<Utc>,
    expected_pence: Option<i64>,
    prices: Option<Prices>,
    exchange: Option<String>,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    fixture: Option<Fixture>,
    #[serde(default)]
    offer_id: Option<String>,
    #[serde(default)]
    task_title: Option<String>,
    #[serde(default)]
    settlement: Option<review::Settlement>,
    #[serde(flatten)]
    details: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
pub struct Log {
    id: String,
    book: String,
    event: String,
    selection: String,
    prices: Prices,
    exchange: Exchange,
    task_id: Option<String>,
    league: Option<String>,
    fixture: Option<Fixture>,
}

#[derive(Serialize)]
pub struct Logged {
    expected_pence: Option<i64>,
    already_logged: bool,
}

pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Bet>>>> {
    let mut bets = store::list::<Bet>(&app.store.open()?, "bet")?;
    bets.retain(|row| !row.value.archived);
    bets.sort_by_key(|row| std::cmp::Reverse(row.value.logged_at));
    bets.truncate(100);
    Ok(Json(bets))
}

pub async fn log(State(app): State<Shared>, Json(input): Json<Log>) -> Result<Json<Logged>> {
    Ok(Json(record(&app.store, input)?))
}

fn record(store: &store::Store, input: Log) -> Result<Logged> {
    let event = input.event.trim();
    let selection = input.selection.trim();
    if input.id.len() != 32
        || !input.id.bytes().all(|byte| byte.is_ascii_hexdigit())
        || event.is_empty()
        || event.len() > 200
        || selection.is_empty()
        || selection.len() > 150
    {
        return Err(Error::bad("Enter the event and selection for the bet."));
    }
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(logged) = previously_logged(&tx, &input)? {
        return Ok(logged);
    }
    books::active(&tx, &input.book)?;
    let result = calculate(input.prices)?;
    let task = if let Some(id) = &input.task_id {
        let details = tasks::find(&tx, id)?;
        check_task(&input, &result, &details)?;
        store::remove(&tx, "task", id)?;
        Some(details.task)
    } else {
        None
    };
    let expected_pence = Some(result.expected_pence);
    let bet = Bet {
        book: input.book,
        event: event.into(),
        selection: selection.into(),
        mode: input.prices.mode,
        logged_at: Utc::now(),
        expected_pence,
        prices: Some(input.prices),
        exchange: Some(input.exchange.key().into()),
        task_id: input.task_id,
        archived: false,
        fixture: input.fixture.filter(valid_fixture),
        offer_id: task.as_ref().and_then(|task| task.plan.offer_id.clone()),
        task_title: task.map(|task| task.title),
        settlement: None,
        details: BTreeMap::new(),
    };
    store::put(&tx, "bet", &input.id, &bet)?;
    tx.commit()?;
    Ok(Logged {
        expected_pence,
        already_logged: false,
    })
}

fn previously_logged(db: &Connection, input: &Log) -> Result<Option<Logged>> {
    if let Some(bet) = store::get::<Bet>(db, "bet", &input.id)? {
        if bet.book != input.book || bet.task_id != input.task_id {
            return Err(Error(
                StatusCode::CONFLICT,
                "That request ID is already used by another bet.",
            ));
        }
        return Ok(Some(Logged {
            expected_pence: bet.expected_pence,
            already_logged: true,
        }));
    }
    let compacted: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM compacted_bets WHERE id=?1)",
        [&input.id],
        |row| row.get(0),
    )?;
    Ok(compacted.then_some(Logged {
        expected_pence: None,
        already_logged: true,
    }))
}

fn check_task(input: &Log, result: &Calculation, details: &tasks::Details) -> Result<()> {
    details.require_single()?;
    let task = &details.task;
    let prices = input.prices;
    if task.book != input.book
        || task.mode != prices.mode
        || task
            .stake
            .is_some_and(|stake| pence(stake) != pence(prices.stake))
        || (prices.mode == Mode::Freebet && task.plan.free_stake_returned != prices.stake_returned)
    {
        return Err(Error::bad(
            "The bet must use the to-do's bookmaker, bet type and stake.",
        ));
    }
    if task
        .plan
        .league
        .as_ref()
        .is_some_and(|league| Some(league) != input.league.as_ref())
        || !task.plan.filters.allows_prices(prices, result)
    {
        return Err(Error::bad(
            "The bet must meet the to-do's league and odds requirements.",
        ));
    }
    if input.fixture.as_ref().is_some_and(|fixture| {
        !valid_fixture(fixture)
            || Some(&fixture.league) != input.league.as_ref()
            || details
                .deadline()
                .is_some_and(|due| fixture.starts_at.with_timezone(&London).date_naive() > due)
    }) {
        return Err(Error::bad(
            "Choose a fixture that meets the to-do's league and deadline.",
        ));
    }
    Ok(())
}

fn valid_fixture(fixture: &Fixture) -> bool {
    !fixture.id.is_empty() && fixture.id.len() <= 128 && league_name(&fixture.league).is_some()
}
