//! ============================================================================
//! Module:      crate::ledger
//! Purpose:     Atomic bet logging, auto-settlement, and idempotent retry handling.
//! Details:     Records matched bets in integer pence, completes linked to-dos
//!              inside the same SQLite transaction, and optionally auto-settles
//!              profit using the user's configured strategy.
//! ============================================================================

pub mod accas;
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
    calculator::{Mode, Prices, calculate, pence},
    football::valid_key,
    maintenance,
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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Bet {
    pub(crate) book: String,
    pub(crate) event: String,
    pub(crate) selection: String,
    pub(crate) mode: Mode,
    pub(crate) logged_at: DateTime<Utc>,
    pub(crate) expected_pence: Option<i64>,
    pub(crate) prices: Option<Prices>,
    pub(crate) exchange: Option<String>,
    #[serde(default)]
    pub(crate) task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) club_id: Option<String>,
    #[serde(default)]
    pub(crate) archived: bool,
    #[serde(default)]
    pub(crate) fixture: Option<Fixture>,
    #[serde(default)]
    pub(crate) offer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) offer_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) offer_label: Option<String>,
    #[serde(default)]
    pub(crate) task_title: Option<String>,
    #[serde(default)]
    pub(crate) settlement: Option<review::Settlement>,
    #[serde(default)]
    pub(crate) hidden_from_overall: bool,
    #[serde(flatten)]
    pub(crate) details: BTreeMap<String, serde_json::Value>,
}

impl Bet {
    /// Returns `true` when this bet was logged as an accumulator.
    pub(crate) fn is_acca(&self) -> bool {
        self.details.contains_key("acca")
    }

    /// Returns the stake in pounds from single `prices` or saved `acca` metadata.
    pub(crate) fn stake_pounds(&self) -> Option<f64> {
        if let Some(prices) = self.prices {
            return Some(prices.stake);
        }
        self.details
            .get("acca")
            .and_then(|v| v.get("stake"))
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
    }

    /// Returns `true` for stake-returned (SR) free bets.
    pub(crate) fn is_stake_returned(&self) -> bool {
        self.prices.is_some_and(|p| p.stake_returned)
            || self
                .details
                .get("acca")
                .and_then(|v| v.get("stake_returned"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
    }

    /// Returns settled net profit in pence, falling back to the open expected estimate.
    pub(crate) fn effective_pence(&self) -> Option<i64> {
        self.settlement
            .as_ref()
            .map(|s| s.net_pence)
            .or(self.expected_pence)
    }
}

#[derive(Deserialize)]
pub struct Log {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) book: String,
    #[serde(default)]
    pub(crate) event: String,
    #[serde(default)]
    pub(crate) selection: String,
    pub(crate) prices: Prices,
    pub(crate) exchange: Exchange,
    pub(crate) task_id: Option<String>,
    #[allow(dead_code)]
    pub(crate) league: Option<String>,
    pub(crate) fixture: Option<Fixture>,
    #[serde(default)]
    pub(crate) offer_group: Option<String>,
    #[serde(default)]
    pub(crate) offer_label: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Logged {
    pub expected_pence: Option<i64>,
    pub already_logged: bool,
    pub auto_settled: bool,
}

/// HTTP handler for `GET /api/bets`; returns up to 100 most recent unarchived bets.
pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Bet>>>> {
    let mut bets = store::list::<Bet>(&app.store.open()?, "bet")?;
    bets.retain(|row| !row.value.archived);
    bets.sort_by_key(|row| std::cmp::Reverse(row.value.logged_at));
    bets.truncate(100);
    Ok(Json(bets))
}

/// HTTP handler for `POST /api/bets`; logs a bet and completes any linked to-do atomically.
pub async fn log(State(app): State<Shared>, Json(input): Json<Log>) -> Result<Json<Logged>> {
    Ok(Json(record(&app.store, input)?))
}

/// Validates and persists a bet record inside an immediate SQLite transaction.
pub(crate) fn record(store: &store::Store, input: Log) -> Result<Logged> {
    let book = input.book.trim();
    let event = input.event.trim();
    let selection = input.selection.trim();
    if input.id.len() != 32
        || !input.id.bytes().all(|byte| byte.is_ascii_hexdigit())
        || event.len() > 200
        || selection.len() > 150
    {
        return Err(Error::bad("Enter valid bet details."));
    }
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(logged) = previously_logged(&tx, &input.id, input.task_id.as_deref(), book)? {
        return Ok(logged);
    }
    if !book.is_empty() {
        books::active(&tx, book)?;
    }
    let result = calculate(input.prices)?;
    let task = if let Some(id) = &input.task_id {
        let details = tasks::find(&tx, id)?;
        check_task(&tx, &input, book, &details)?;
        store::remove(&tx, "task", id)?;
        Some(details.task)
    } else {
        None
    };
    let logging = maintenance::read_config(&tx)?;
    let profit_pence = if logging.auto_log_profit {
        result.profit_for(logging.profit_strategy)
    } else {
        result.expected_pence
    };
    let expected_pence = Some(profit_pence);
    let now = Utc::now();
    let settlement = logging
        .auto_log_profit
        .then(|| review::Settlement::auto(profit_pence, now.with_timezone(&London).date_naive()));
    let event_label = if event.is_empty() {
        "Matched bet"
    } else {
        event
    };
    let explicit_group = tasks::normalise_offer_group(input.offer_group.as_deref())?;
    let explicit_label = tasks::normalise_offer_label(input.offer_label.as_deref())?;
    let offer_group = explicit_group.or_else(|| task.as_ref().and_then(|t| t.offer_group.clone()));
    let offer_label = explicit_label.or_else(|| task.as_ref().and_then(|t| t.offer_label.clone()));
    let bet = Bet {
        book: book.into(),
        event: event_label.into(),
        selection: selection.into(),
        mode: input.prices.mode,
        logged_at: now,
        expected_pence,
        prices: Some(input.prices),
        exchange: Some(input.exchange.key().into()),
        task_id: input.task_id,
        club_id: task.as_ref().and_then(|task| task.club_id.clone()),
        archived: false,
        fixture: input.fixture.filter(valid_fixture),
        offer_id: task.as_ref().and_then(|task| task.plan.offer_id.clone()),
        offer_group,
        offer_label,
        task_title: task.map(|task| task.title),
        settlement,
        hidden_from_overall: false,
        details: BTreeMap::new(),
    };
    store::put(&tx, "bet", &input.id, &bet)?;
    tx.commit()?;
    Ok(Logged {
        expected_pence,
        already_logged: false,
        auto_settled: logging.auto_log_profit,
    })
}

/// Resolve retries before reading a to-do that a successful request already completed.
fn previously_logged(
    db: &Connection,
    id: &str,
    task_id: Option<&str>,
    book: &str,
) -> Result<Option<Logged>> {
    if let Some(bet) = store::get::<Bet>(db, "bet", id)? {
        if bet.book != book || bet.task_id.as_deref() != task_id {
            return Err(Error(
                StatusCode::CONFLICT,
                "That request ID is already used by another bet.",
            ));
        }
        return Ok(Some(Logged {
            expected_pence: bet.expected_pence,
            already_logged: true,
            auto_settled: bet.settlement.is_some(),
        }));
    }
    let compacted = store::has_compacted_bet(db, id)?;
    Ok(compacted.then_some(Logged {
        expected_pence: None,
        already_logged: true,
        auto_settled: false,
    }))
}

fn check_task(
    db: &Connection,
    input: &Log,
    book: &str,
    details: &tasks::Details,
) -> Result<()> {
    details.require_single_in(db)?;
    let task = &details.task;
    let prices = input.prices;
    if task.book != book
        || task.mode != prices.mode
        || task
            .stake
            .is_some_and(|stake| pence(stake) != pence(prices.stake))
        || (prices.mode == Mode::Freebet && task.plan.free_stake_returned != prices.stake_returned)
        || (prices.mode == Mode::Boost
            && task
                .plan
                .boost_pct
                .is_some_and(|pct| (pct - prices.boost_pct).abs() > 1e-6))
    {
        return Err(Error::bad(
            "The bet must use the to-do's bookmaker, bet type and stake.",
        ));
    }
    Ok(())
}

fn valid_fixture(fixture: &Fixture) -> bool {
    !fixture.id.is_empty() && fixture.id.len() <= 128 && valid_key(&fixture.league)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        store::Store,
        tasks::{Filters, Format, Plan, Task},
    };
    use chrono::TimeZone;
    use serde_json::json;

    fn sample_prices(mode: Mode, stake: f64, back: f64) -> Prices {
        Prices {
            back,
            lay: back + 0.1,
            stake,
            commission: 2.0,
            mode,
            stake_returned: false,
            boost_pct: if mode == Mode::Boost { 25.0 } else { 0.0 },
        }
    }

    fn seed_book_and_task(store: &Store) {
        let db = store.open().unwrap();
        store::put(
            &db,
            "book",
            "coral",
            &json!({ "name": "Coral", "feed": "coral", "status": "known" }),
        )
        .unwrap();
        store::put(
            &db,
            "book",
            "other",
            &json!({ "name": "Other", "feed": "other", "status": "known" }),
        )
        .unwrap();
        let task = Task {
            book: "coral".into(),
            title: "Bet £10 get £10".into(),
            mode: Mode::Qualifying,
            stake: Some(10.0),
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: String::new(),
            plan: Plan {
                league: Some("soccer_epl".into()),
                due: chrono::NaiveDate::from_ymd_opt(2026, 12, 20),
                offer_id: None,
                filters: Filters {
                    min_back: Some(2.0),
                    max_back: None,
                    max_liability: None,
                    min_liquidity: None,
                },
                free_stake_returned: false,
                boost_pct: None,
            },
            club_id: None,
            offer_group: None,
            offer_label: None,
        };
        store::put(&db, "task", "todo-1", &task).unwrap();
    }

    #[test]
    fn logs_bet_and_completes_task_atomically_and_handles_retries() {
        let dir = std::env::temp_dir().join(format!("dockodds-ledger-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        seed_book_and_task(&store);

        let fixture = Fixture {
            id: "fx-1".into(),
            league: "soccer_epl".into(),
            starts_at: Utc.with_ymd_and_hms(2026, 12, 18, 15, 0, 0).unwrap(),
        };
        let input = Log {
            id: "0000000000000000000000000000000a".into(),
            book: "coral".into(),
            event: "Arsenal v Chelsea".into(),
            selection: "Arsenal".into(),
            prices: sample_prices(Mode::Qualifying, 10.0, 2.5),
            exchange: Exchange::Smarkets,
            task_id: Some("todo-1".into()),
            league: Some("soccer_epl".into()),
            fixture: Some(fixture.clone()),
            offer_group: None,
            offer_label: None,
        };

        let first = record(&store, input).unwrap();
        assert!(!first.already_logged);
        assert!(first.expected_pence.is_some());
        assert!(store::get::<Task>(&store.open().unwrap(), "task", "todo-1").unwrap().is_none());

        let retry = record(
            &store,
            Log {
                id: "0000000000000000000000000000000a".into(),
                book: "coral".into(),
                event: "Arsenal v Chelsea".into(),
                selection: "Arsenal".into(),
                prices: sample_prices(Mode::Qualifying, 10.0, 2.5),
                exchange: Exchange::Smarkets,
                task_id: Some("todo-1".into()),
                league: Some("soccer_epl".into()),
                fixture: Some(fixture.clone()),
                offer_group: None,
                offer_label: None,
            },
        )
        .unwrap();
        assert!(retry.already_logged);
        assert_eq!(retry.expected_pence, first.expected_pence);

        let conflict = record(
            &store,
            Log {
                id: "0000000000000000000000000000000a".into(),
                book: "other".into(),
                event: "Arsenal v Chelsea".into(),
                selection: "Arsenal".into(),
                prices: sample_prices(Mode::Qualifying, 10.0, 2.5),
                exchange: Exchange::Smarkets,
                task_id: None,
                league: Some("soccer_epl".into()),
                fixture: Some(fixture),
                offer_group: None,
                offer_label: None,
            },
        );
        assert_eq!(conflict.unwrap_err().0, StatusCode::CONFLICT);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn allows_logging_task_bet_with_any_fixture_league_or_deadline() {
        let dir = std::env::temp_dir().join(format!("dockodds-ledger-check-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        seed_book_and_task(&store);

        let wrong_book = Log {
            id: "0000000000000000000000000000000c".into(),
            book: "other".into(),
            event: "Arsenal v Chelsea".into(),
            selection: "Arsenal".into(),
            prices: sample_prices(Mode::Qualifying, 10.0, 2.5),
            exchange: Exchange::Smarkets,
            task_id: Some("todo-1".into()),
            league: None,
            fixture: None,
            offer_group: None,
            offer_label: None,
        };
        assert_eq!(record(&store, wrong_book).unwrap_err().0, StatusCode::BAD_REQUEST);
        assert!(store::get::<Task>(&store.open().unwrap(), "task", "todo-1").unwrap().is_some());

        let next_3_days_fixture = Log {
            id: "0000000000000000000000000000000b".into(),
            book: "coral".into(),
            event: "Arsenal v Chelsea".into(),
            selection: "Arsenal".into(),
            prices: sample_prices(Mode::Qualifying, 10.0, 1.5),
            exchange: Exchange::Smarkets,
            task_id: Some("todo-1".into()),
            league: None,
            fixture: Some(Fixture {
                id: "late".into(),
                league: "soccer_efl_champ".into(),
                starts_at: Utc.with_ymd_and_hms(2026, 12, 22, 15, 0, 0).unwrap(),
            }),
            offer_group: None,
            offer_label: None,
        };
        assert!(record(&store, next_3_days_fixture).is_ok());
        assert!(store::get::<Task>(&store.open().unwrap(), "task", "todo-1").unwrap().is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn auto_logs_settled_profit_using_configured_strategy() {
        use crate::calculator::ProfitStrategy;
        use crate::maintenance::Config;

        let dir = std::env::temp_dir().join(format!("dockodds-ledger-autolog-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        seed_book_and_task(&store);

        // back=3.0, lay=3.1, stake=10, comm=2% -> lay_stake=9.74, win=-0.45 (-45p), lose=-0.45 (-45p)
        // Use stake=1, back=1.01, lay=3.5, comm=0 -> win=-0.72 (-72p), lose=-0.71 (-71p)
        // Use stake=10, back=3.0, lay=3.05, comm=2% -> let's pick clean numbers with distinct win/lose:
        // stake=10, back=4.0, lay=4.2, comm=0 -> lay_stake=9.52, win=30 - 30.464 = -0.46 (-46p), lose=9.52 - 10 = -0.48 (-48p)
        let prices = Prices {
            back: 4.0,
            lay: 4.2,
            stake: 10.0,
            commission: 0.0,
            mode: Mode::Qualifying,
            stake_returned: false,
            boost_pct: 0.0,
        };
        let calc = calculate(prices).unwrap();
        assert_eq!(pence(calc.win), -46);
        assert_eq!(pence(calc.lose), -48);

        for (id, strategy, expected) in [
            ("000000000000000000000000000000d1", ProfitStrategy::Lesser, -48),
            ("000000000000000000000000000000d2", ProfitStrategy::Greater, -46),
            ("000000000000000000000000000000d3", ProfitStrategy::FiftyFifty, -47),
        ] {
            store::put(
                &store.open().unwrap(),
                "settings",
                "maintenance",
                &Config {
                    bet_retention_days: 180,
                    auto_log_profit: true,
                    profit_strategy: strategy,
                },
            )
            .unwrap();
            let logged = record(
                &store,
                Log {
                    id: id.into(),
                    book: "coral".into(),
                    event: "Arsenal v Chelsea".into(),
                    selection: "Arsenal".into(),
                    prices,
                    exchange: Exchange::Smarkets,
                    task_id: None,
                    league: Some("soccer_epl".into()),
                    fixture: None,
                    offer_group: None,
                    offer_label: None,
                },
            )
            .unwrap();
            assert!(logged.auto_settled);
            assert_eq!(logged.expected_pence, Some(expected));
            let saved: Bet = store::get(&store.open().unwrap(), "bet", id).unwrap().unwrap();
            assert!(saved.settlement.is_some());
            assert_eq!(saved.expected_pence, Some(expected));
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn logs_bet_with_only_odds_and_exchange() {
        let dir = std::env::temp_dir().join(format!("dockodds-ledger-minimal-{}", store::id()));
        let store = Store::new(&dir).unwrap();

        let logged = record(
            &store,
            Log {
                id: "000000000000000000000000000000e1".into(),
                book: String::new(),
                event: String::new(),
                selection: String::new(),
                prices: sample_prices(Mode::Qualifying, 10.0, 3.0),
                exchange: Exchange::Smarkets,
                task_id: None,
                league: None,
                fixture: None,
                offer_group: None,
                offer_label: None,
            },
        )
        .unwrap();
        assert!(!logged.already_logged);
        assert_eq!(logged.expected_pence, Some(-45));
        let saved: Bet = store::get(&store.open().unwrap(), "bet", "000000000000000000000000000000e1")
            .unwrap()
            .unwrap();
        assert_eq!(saved.book, "");
        assert_eq!(saved.event, "Matched bet");
        assert_eq!(saved.selection, "");

        let _ = std::fs::remove_dir_all(dir);
    }
}
