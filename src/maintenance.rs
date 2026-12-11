use std::time::Duration;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::{
    StartupResult, calculations, ledger, odds,
    server::{Error, Result, Shared},
    store::{self, Store},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Config {
    pub interval_minutes: u32,
    pub calc_retention_days: u16,
    pub bet_retention_days: u16,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunReport {
    pub ran_at: DateTime<Utc>,
    pub condensed_calculations: usize,
    pub condensed_bets: usize,
    pub pruned_odds: usize,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub config: Config,
    pub last_run: Option<RunReport>,
}

pub struct Maintenance {
    defaults: Config,
    wake: Notify,
}

impl Maintenance {
    pub fn from_env() -> StartupResult<Self> {
        let defaults = Config {
            interval_minutes: env_u32("CLEANUP_INTERVAL_MINUTES", 60)?,
            calc_retention_days: env_u16("CALC_RETENTION_DAYS", 14)?,
            bet_retention_days: env_u16("BET_RETENTION_DAYS", 180)?,
        };
        validate_config(defaults).map_err(|error| error.1)?;
        Ok(Self {
            defaults,
            wake: Notify::new(),
        })
    }

    pub fn config(&self, db: &Connection) -> Result<Config> {
        Ok(store::get(db, "settings", "maintenance")?.unwrap_or(self.defaults))
    }

    pub fn notify_updated(&self) {
        self.wake.notify_one();
    }
}

pub fn validate_config(config: Config) -> Result<()> {
    if config.interval_minutes != 0 && !(5..=10_080).contains(&config.interval_minutes) {
        return Err(Error::bad(
            "Set the cleanup timer to 0 (off) or between 5 and 10,080 minutes.",
        ));
    }
    if config.calc_retention_days > 3_650 {
        return Err(Error::bad(
            "Keep raw calculations for between 0 and 3,650 days.",
        ));
    }
    if !(1..=3_650).contains(&config.bet_retention_days) {
        return Err(Error::bad(
            "Keep settled bets for between 1 and 3,650 days.",
        ));
    }
    Ok(())
}

pub fn run_once(store: &Store, config: Config, now: DateTime<Utc>) -> Result<RunReport> {
    let calc_cutoff = now - chrono::Duration::days(i64::from(config.calc_retention_days));
    let bet_cutoff =
        now.with_timezone(&London).date_naive() - chrono::Days::new(u64::from(config.bet_retention_days));

    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let condensed_calculations = calculations::condense_before(&tx, calc_cutoff)?;
    let condensed_bets = ledger::review::compact_settled_before(&tx, bet_cutoff)?;
    let pruned_odds = odds::cache::prune_expired(&tx, now)?;

    let report = RunReport {
        ran_at: now,
        condensed_calculations,
        condensed_bets,
        pruned_odds,
    };
    store::put(&tx, "maintenance", "last-run", &report)?;
    tx.commit()?;

    if condensed_calculations + condensed_bets + pruned_odds > 0 {
        let _ = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    Ok(report)
}

pub fn spawn_timer(app: Shared) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let interval = match app.store.open() {
                Ok(db) => app
                    .maintenance
                    .config(&db)
                    .map(|cfg| cfg.interval_minutes)
                    .unwrap_or(60),
                Err(_) => 60,
            };
            if interval == 0 {
                app.maintenance.wake.notified().await;
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(u64::from(interval) * 60)) => {
                    let task_app = app.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Ok(db) = task_app.store.open()
                            && let Ok(config) = task_app.maintenance.config(&db)
                            && config.interval_minutes > 0
                        {
                            let _ = run_once(&task_app.store, config, Utc::now());
                        }
                    })
                    .await;
                }
                _ = app.maintenance.wake.notified() => {}
            }
        }
    })
}

pub async fn show(State(app): State<Shared>) -> Result<Json<Status>> {
    let db = app.store.open()?;
    let config = app.maintenance.config(&db)?;
    let last_run = store::get(&db, "maintenance", "last-run")?;
    Ok(Json(Status { config, last_run }))
}

pub async fn save(State(app): State<Shared>, Json(config): Json<Config>) -> Result<StatusCode> {
    validate_config(config)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, "settings", "maintenance", &config)?;
    tx.commit()?;
    app.maintenance.notify_updated();
    Ok(StatusCode::NO_CONTENT)
}

pub async fn run_now(State(app): State<Shared>) -> Result<Json<RunReport>> {
    let task_app = app.clone();
    let report = tokio::task::spawn_blocking(move || {
        let config = task_app.maintenance.config(&task_app.store.open()?)?;
        run_once(&task_app.store, config, Utc::now())
    })
    .await
    .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Cleanup task failed."))??;
    Ok(Json(report))
}

fn env_u32(name: &str, default: u32) -> StartupResult<u32> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{name} must be a non-negative whole number.").into()),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(format!("{name} must be a non-negative whole number.").into()),
    }
}

fn env_u16(name: &str, default: u16) -> StartupResult<u16> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{name} must be a non-negative whole number.").into()),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(format!("{name} must be a non-negative whole number.").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculator::{Mode, Prices, calculate};
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn validates_timer_and_retention_bounds() {
        assert!(validate_config(Config {
            interval_minutes: 0,
            calc_retention_days: 0,
            bet_retention_days: 1,
        })
        .is_ok());
        assert!(validate_config(Config {
            interval_minutes: 4,
            calc_retention_days: 14,
            bet_retention_days: 180,
        })
        .is_err());
        assert!(validate_config(Config {
            interval_minutes: 60,
            calc_retention_days: 4_000,
            bet_retention_days: 180,
        })
        .is_err());
        assert!(validate_config(Config {
            interval_minutes: 60,
            calc_retention_days: 14,
            bet_retention_days: 0,
        })
        .is_err());
    }

    #[test]
    fn condenses_old_calculations_settled_bets_and_stale_odds_without_touching_pending_items() {
        let dir = std::env::temp_dir().join(format!("dockodds-maint-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 16, 0, 0).unwrap();

        let prices = Prices {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        };
        let calc = calculate(prices).unwrap();
        calculations::record_at(&db, prices, &calc, now - chrono::Duration::days(20)).unwrap();
        calculations::record_at(&db, prices, &calc, now - chrono::Duration::days(2)).unwrap();

        store::put(
            &db,
            "bet",
            "old-settled",
            &json!({
                "book": "coral", "event": "Old match", "selection": "Home",
                "mode": "qualifying", "logged_at": "2026-01-10T12:00:00Z",
                "expected_pence": -45, "exchange": "smarkets",
                "settlement": {
                    "net_pence": 500, "date": "2026-01-11",
                    "withdrawals": [{ "venue": "bookmaker", "amount_pence": 2000, "withdrawn_at": "2026-01-12T12:00:00Z" }]
                }
            }),
        )
        .unwrap();
        store::put(
            &db,
            "bet",
            "pending-withdrawal",
            &json!({
                "book": "coral", "event": "Pending match", "selection": "Home",
                "mode": "qualifying", "logged_at": "2026-01-10T12:00:00Z",
                "expected_pence": -45, "exchange": "smarkets",
                "settlement": {
                    "net_pence": 300, "date": "2026-01-11",
                    "withdrawals": [{ "venue": "bookmaker", "amount_pence": 1500, "withdrawn_at": null }]
                }
            }),
        )
        .unwrap();

        store::put(
            &db,
            "odds",
            "soccer_epl/old/smarkets",
            &json!({ "fetched_at": now - chrono::Duration::hours(72), "events": [] }),
        )
        .unwrap();
        store::put(
            &db,
            "odds",
            "soccer_epl/fresh/smarkets",
            &json!({ "fetched_at": now - chrono::Duration::hours(1), "events": [] }),
        )
        .unwrap();

        let report = run_once(
            &store,
            Config {
                interval_minutes: 60,
                calc_retention_days: 14,
                bet_retention_days: 90,
            },
            now,
        )
        .unwrap();

        assert_eq!(report.condensed_calculations, 1);
        assert_eq!(report.condensed_bets, 1);
        assert_eq!(report.pruned_odds, 1);

        let calc_overview = calculations::overview(&db).unwrap();
        assert_eq!(calc_overview.raw_count, 1);
        assert_eq!(calc_overview.totals.condensed_count, 1);

        assert!(store::get::<serde_json::Value>(&db, "bet", "old-settled").unwrap().is_none());
        assert!(store::get::<serde_json::Value>(&db, "bet", "pending-withdrawal").unwrap().is_some());
        assert!(store::get::<serde_json::Value>(&db, "odds", "soccer_epl/old/smarkets").unwrap().is_none());
        assert!(store::get::<serde_json::Value>(&db, "odds", "soccer_epl/fresh/smarkets").unwrap().is_some());

        let compacted_flag: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM compacted_bets WHERE id='old-settled')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(compacted_flag);

        let _ = std::fs::remove_dir_all(dir);
    }
}
