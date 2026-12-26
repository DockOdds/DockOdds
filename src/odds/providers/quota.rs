//! ============================================================================
//! Module:      crate::odds::providers::quota
//! Purpose:     Per-key monthly quota tracking and balance reconciliation.
//! Details:     Hashes API keys with SHA-256 for storage keys, resets monthly
//!              counters automatically on UTC month boundaries, and reserves
//!              credits before outbound provider requests.
//! ============================================================================

use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    server::{Error, Result},
    settings::Source,
    store::{self, Store},
};

/// Quota reset cadence for an odds API provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaPeriod {
    Monthly,
    Daily,
}

impl QuotaPeriod {
    /// Returns the reset cadence for `source` (PropLine is daily UTC; others monthly UTC).
    pub fn for_source(source: Source) -> Self {
        match source {
            Source::PropLine => Self::Daily,
            Source::TheOddsApi | Source::Oddspapi | Source::Manual => Self::Monthly,
        }
    }

    fn key(self, now: DateTime<Utc>) -> String {
        match self {
            Self::Daily => now.format("%Y-%m-%d").to_string(),
            Self::Monthly => now.format("%Y-%m").to_string(),
        }
    }
}

pub struct Budget<'a> {
    store: &'a Store,
    pub id: String,
    pub limit: u32,
    source: Source,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Quota {
    pub remaining: Option<u32>,
    pub spent: u32,
    month: String,
    #[serde(alias = "checked")]
    pub checked_at: Option<DateTime<Utc>>,
}

impl<'a> Budget<'a> {
    /// Creates a quota budget scoped to the SHA-256 hash of `key` and monthly `limit`.
    pub fn new(store: &'a Store, source: Source, key: &str, limit: u32) -> Self {
        let hash = format!("{:x}", Sha256::digest(key));
        let id = match source {
            Source::Oddspapi => format!("oddspapi/{hash}"),
            Source::PropLine => format!("propline/{hash}"),
            Source::TheOddsApi | Source::Manual => hash,
        };
        Self {
            store,
            id,
            limit,
            source,
        }
    }

    /// Reads the current UTC month's persisted quota state without contacting any provider.
    pub fn read(&self) -> Result<Quota> {
        self.load(&self.store.open()?)
    }

    /// Verifies that both the provider balance and monthly app limit can cover `cost`.
    pub fn require(&self, cost: u32) -> Result<()> {
        self.check(&self.read()?, cost)
    }

    /// Atomically reserves `cost` credits in SQLite prior to issuing a paid provider request.
    pub fn reserve(&self, cost: u32) -> Result<()> {
        let mut db = self.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut usage = self.load(&tx)?;
        self.check(&usage, cost)?;
        usage.spent += cost;
        usage.remaining = usage.remaining.map(|left| left - cost);
        self.save(&tx, &usage)?;
        tx.commit()?;
        Ok(())
    }

    /// Reconciles verified remaining balance and actual request cost returned by the provider.
    pub fn reconcile(&self, remaining: Option<u32>, cost: Option<(u32, u32)>) -> Result<()> {
        let mut db = self.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut usage = self.load(&tx)?;
        if let Some(remaining) = remaining {
            let now = Utc::now();
            let recent = usage
                .checked_at
                .is_some_and(|at| at > now - chrono::Duration::seconds(10));
            usage.remaining = Some(if self.source == Source::Oddspapi && recent {
                usage
                    .remaining
                    .map_or(remaining, |left| left.min(remaining))
            } else {
                remaining
            });
            usage.checked_at = Some(now);
        }
        if let Some((estimate, actual)) = cost {
            usage.spent = usage.spent.saturating_sub(estimate).saturating_add(actual);
        }
        self.save(&tx, &usage)?;
        tx.commit()?;
        Ok(())
    }

    /// Reconciles verified daily remaining balance and provider-reported daily spend.
    pub fn reconcile_daily(&self, remaining: Option<u32>, daily_used: Option<u32>) -> Result<()> {
        let mut db = self.store.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut usage = self.load(&tx)?;
        if let Some(remaining) = remaining {
            usage.remaining = Some(remaining);
            usage.checked_at = Some(Utc::now());
        }
        if let Some(used) = daily_used {
            usage.spent = usage.spent.max(used);
        }
        self.save(&tx, &usage)?;
        tx.commit()?;
        Ok(())
    }

    fn check(&self, usage: &Quota, cost: u32) -> Result<()> {
        if usage.remaining.is_none_or(|remaining| remaining < cost)
            || cost > self.limit.saturating_sub(usage.spent)
        {
            return Err(Error::bad(
                match QuotaPeriod::for_source(self.source) {
                    QuotaPeriod::Daily => {
                        "The verified provider balance or daily app limit is too low."
                    }
                    QuotaPeriod::Monthly => {
                        "The verified provider balance or monthly app limit is too low."
                    }
                },
            ));
        }
        Ok(())
    }

    fn load(&self, db: &Connection) -> Result<Quota> {
        let usage = store::get::<Quota>(db, "quota", &self.id)?.unwrap_or_default();
        let period = QuotaPeriod::for_source(self.source).key(Utc::now());
        Ok(if usage.month == period {
            usage
        } else {
            Quota {
                month: period,
                ..Quota::default()
            }
        })
    }

    /// Persists quota state, keeping legacy `checked` timestamp naming for OddsPapi records.
    fn save(&self, db: &Connection, usage: &Quota) -> Result<()> {
        if self.source == Source::Oddspapi {
            // Older installs use a different timestamp field for this provider.
            let mut value = serde_json::to_value(usage)?;
            if let Some(object) = value.as_object_mut() {
                let checked = object.remove("checked_at").unwrap_or(serde_json::Value::Null);
                object.insert("checked".into(), checked);
            }
            return store::put(db, "quota", &self.id, &value);
        }
        store::put(db, "quota", &self.id, usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserves_reconciles_and_enforces_limits() {
        let dir = std::env::temp_dir().join(format!("dockodds-quota-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let budget = Budget::new(&store, Source::TheOddsApi, "test-key-123", 10);

        assert!(budget.require(1).is_err());
        budget.reconcile(Some(5), None).unwrap();
        budget.require(1).unwrap();
        budget.reserve(3).unwrap();

        let after_reserve = budget.read().unwrap();
        assert_eq!(after_reserve.spent, 3);
        assert_eq!(after_reserve.remaining, Some(2));
        assert!(budget.require(3).is_err());

        budget.reconcile(Some(4), Some((3, 1))).unwrap();
        let reconciled = budget.read().unwrap();
        assert_eq!(reconciled.spent, 1);
        assert_eq!(reconciled.remaining, Some(4));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn persists_oddspapi_checked_field_and_resets_old_month() {
        let dir = std::env::temp_dir().join(format!("dockodds-quota-papi-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let budget = Budget::new(&store, Source::Oddspapi, "papi-key", 10);

        budget.reconcile(Some(20), None).unwrap();
        let raw: serde_json::Value = store::get(&store.open().unwrap(), "quota", &budget.id)
            .unwrap()
            .unwrap();
        assert!(raw.get("checked").is_some());
        assert!(raw.get("checked_at").is_none());

        store::put(
            &store.open().unwrap(),
            "quota",
            &budget.id,
            &serde_json::json!({ "remaining": 9, "spent": 8, "month": "2020-01" }),
        )
        .unwrap();
        let reset = budget.read().unwrap();
        assert_eq!(reset.spent, 0);
        assert_eq!(reset.remaining, None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn propline_quota_resets_daily_and_syncs_daily_used() {
        let dir = std::env::temp_dir().join(format!("dockodds-quota-propline-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let budget = Budget::new(&store, Source::PropLine, "propline-key", 1000);

        budget.reconcile_daily(Some(750), Some(250)).unwrap();
        let synced = budget.read().unwrap();
        assert_eq!(synced.spent, 250);
        assert_eq!(synced.remaining, Some(750));

        // Previous UTC day resets cleanly to 0 spent.
        store::put(
            &store.open().unwrap(),
            "quota",
            &budget.id,
            &serde_json::json!({ "remaining": 100, "spent": 900, "month": "2020-01-01" }),
        )
        .unwrap();
        let reset = budget.read().unwrap();
        assert_eq!(reset.spent, 0);
        assert_eq!(reset.remaining, None);

        let _ = std::fs::remove_dir_all(dir);
    }
}
