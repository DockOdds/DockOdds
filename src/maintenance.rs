//! ============================================================================
//! Module:      crate::maintenance
//! Purpose:     Bet history retention compaction and auto-log profit settings.
//! Details:     Manages the daily background retention task that rolls old
//!              settled bets into carried-forward totals and exposes settings
//!              handlers for `GET`/`PUT /api/maintenance`.
//! ============================================================================

use std::time::Duration;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::{
    StartupResult,
    calculator::ProfitStrategy,
    ledger,
    server::{Error, Result, Shared},
    store::{self, Store},
};

const DEFAULT_BET_RETENTION_DAYS: u16 = 180;
const RETENTION_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

fn default_bet_retention_days() -> u16 {
    DEFAULT_BET_RETENTION_DAYS
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Config {
    #[serde(default = "default_bet_retention_days")]
    pub bet_retention_days: u16,
    #[serde(default)]
    pub auto_log_profit: bool,
    #[serde(default)]
    pub profit_strategy: ProfitStrategy,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bet_retention_days: DEFAULT_BET_RETENTION_DAYS,
            auto_log_profit: false,
            profit_strategy: ProfitStrategy::Lesser,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub config: Config,
}

pub struct Maintenance {
    defaults: Config,
    wake: Notify,
}

impl Maintenance {
    /// Loads default retention settings from environment variables and validates bounds.
    pub fn from_env() -> StartupResult<Self> {
        let defaults = Config {
            bet_retention_days: env_u16("BET_RETENTION_DAYS", DEFAULT_BET_RETENTION_DAYS)?,
            auto_log_profit: false,
            profit_strategy: ProfitStrategy::Lesser,
        };
        validate_config(defaults).map_err(|error| error.1)?;
        Ok(Self {
            defaults,
            wake: Notify::new(),
        })
    }

    /// Reads persisted maintenance config from SQLite, falling back to env defaults.
    pub fn config(&self, db: &Connection) -> Result<Config> {
        Ok(store::get(db, "settings", "maintenance")?.unwrap_or(self.defaults))
    }

    /// Wakes the background retention worker after a settings update.
    pub fn notify_updated(&self) {
        self.wake.notify_one();
    }
}

/// Reads persisted bet-history and auto-log configuration inside an open connection.
pub fn read_config(db: &Connection) -> Result<Config> {
    Ok(store::get(db, "settings", "maintenance")?.unwrap_or_default())
}

/// Validates that `bet_retention_days` lies within `[1, 3650]`.
pub fn validate_config(config: Config) -> Result<()> {
    if !(1..=3_650).contains(&config.bet_retention_days) {
        return Err(Error::bad(
            "Keep bet history for between 1 and 3,650 days.",
        ));
    }
    Ok(())
}

/// Compacts settled bets older than `bet_retention_days` (UK date) into carried totals.
///
/// Parameters:
/// - `store`: Application SQLite store.
/// - `bet_retention_days`: Number of days of settled history to keep uncompacted.
/// - `now`: Current UTC timestamp used to compute the UK cutoff date.
///
/// Returns:
/// - Number of settled bets rolled up during this run.
pub fn compact_history(store: &Store, bet_retention_days: u16, now: DateTime<Utc>) -> Result<usize> {
    let bet_cutoff = now.with_timezone(&London).date_naive()
        - chrono::Days::new(u64::from(bet_retention_days));

    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let compacted = ledger::review::compact_settled_before(&tx, bet_cutoff)?;
    tx.commit()?;

    if compacted > 0 {
        let _ = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    Ok(compacted)
}

/// Spawns the periodic background task that enforces bet-history retention.
pub fn spawn_retention_task(app: Shared) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let task_app = app.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(db) = task_app.store.open()
                    && let Ok(config) = task_app.maintenance.config(&db)
                {
                    let _ = compact_history(&task_app.store, config.bet_retention_days, Utc::now());
                }
            })
            .await;

            tokio::select! {
                _ = tokio::time::sleep(RETENTION_CHECK_INTERVAL) => {}
                _ = app.maintenance.wake.notified() => {}
            }
        }
    })
}

/// HTTP handler for `GET /api/maintenance`.
pub async fn show(State(app): State<Shared>) -> Result<Json<Status>> {
    let db = app.store.open()?;
    let config = app.maintenance.config(&db)?;
    Ok(Json(Status { config }))
}

/// HTTP handler for `PUT /api/maintenance`; validates and saves retention/auto-log settings.
pub async fn save(State(app): State<Shared>, Json(config): Json<Config>) -> Result<StatusCode> {
    validate_config(config)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, "settings", "maintenance", &config)?;
    if config.auto_log_profit {
        ledger::review::auto_settle_open_bets(&tx, config.profit_strategy)?;
    }
    tx.commit()?;
    app.maintenance.notify_updated();
    Ok(StatusCode::NO_CONTENT)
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
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn validates_bet_retention_bounds_and_deserializes_legacy_config() {
        assert!(validate_config(Config {
            bet_retention_days: 1,
            auto_log_profit: false,
            profit_strategy: ProfitStrategy::Lesser,
        })
        .is_ok());
        assert!(validate_config(Config {
            bet_retention_days: 0,
            auto_log_profit: false,
            profit_strategy: ProfitStrategy::Lesser,
        })
        .is_err());
        assert!(validate_config(Config {
            bet_retention_days: 3_651,
            auto_log_profit: true,
            profit_strategy: ProfitStrategy::FiftyFifty,
        })
        .is_err());

        let legacy: Config = serde_json::from_value(json!({
            "interval_minutes": 60,
            "calc_retention_days": 14,
            "bet_retention_days": 90
        }))
        .unwrap();
        assert_eq!(legacy.bet_retention_days, 90);
        assert!(!legacy.auto_log_profit);
        assert_eq!(legacy.profit_strategy, ProfitStrategy::Lesser);
    }

    #[test]
    fn compacts_old_settled_bets_without_touching_pending_items() {
        let dir = std::env::temp_dir().join(format!("dockodds-maint-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 16, 0, 0).unwrap();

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

        let compacted = compact_history(&store, 90, now).unwrap();
        assert_eq!(compacted, 1);

        assert!(store::get::<serde_json::Value>(&db, "bet", "old-settled").unwrap().is_none());
        assert!(store::get::<serde_json::Value>(&db, "bet", "pending-withdrawal").unwrap().is_some());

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
