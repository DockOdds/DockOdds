use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    server::{Error, Result},
    settings::Source,
    store::{self, Store},
};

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
    pub fn new(store: &'a Store, source: Source, key: &str, limit: u32) -> Self {
        let hash = format!("{:x}", Sha256::digest(key));
        let id = if source == Source::Oddspapi {
            format!("oddspapi/{hash}")
        } else {
            hash
        };
        Self {
            store,
            id,
            limit,
            source,
        }
    }

    pub fn read(&self) -> Result<Quota> {
        self.load(&self.store.open()?)
    }

    pub fn require(&self, cost: u32) -> Result<()> {
        self.check(&self.read()?, cost)
    }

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

    fn check(&self, usage: &Quota, cost: u32) -> Result<()> {
        if usage.remaining.is_none_or(|remaining| remaining < cost)
            || cost > self.limit.saturating_sub(usage.spent)
        {
            return Err(Error::bad(
                "The verified provider balance or monthly app limit is too low.",
            ));
        }
        Ok(())
    }

    fn load(&self, db: &Connection) -> Result<Quota> {
        let usage = store::get::<Quota>(db, "quota", &self.id)?.unwrap_or_default();
        let month = Utc::now().format("%Y-%m").to_string();
        Ok(if usage.month == month {
            usage
        } else {
            Quota {
                month,
                ..Quota::default()
            }
        })
    }

    fn save(&self, db: &Connection, usage: &Quota) -> Result<()> {
        if self.source == Source::Oddspapi {
            // Older installs use a different timestamp field for this provider.
            let mut value = serde_json::to_value(usage)?;
            let checked = value["checked_at"].take();
            value.as_object_mut().unwrap().remove("checked_at");
            value["checked"] = checked;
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
}
