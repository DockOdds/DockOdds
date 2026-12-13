//! ============================================================================
//! Module:      crate::ledger::rounding
//! Purpose:     One-time startup migration repairing legacy open-bet rounding.
//! Details:     Updates open bet estimates that used legacy floor rounding to
//!              half-penny-compensated integer pence once per database.
//! ============================================================================

use rusqlite::{Connection, TransactionBehavior};

use crate::{
    StartupResult,
    calculator::{Mode, calculate, previous_expected_pence},
    store::{self, Store},
};

use super::Bet;

const MIGRATION: &str = "open-estimate-rounding-v1";

/// Runs the one-time open-bet estimate rounding repair migration if not already applied.
pub fn repair_open_estimates(store: &Store) -> StartupResult<()> {
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if store::get::<bool>(&tx, "maintenance", MIGRATION)
        .map_err(|_| "Could not read ledger maintenance state.")?
        == Some(true)
    {
        return Ok(());
    }
    repair(&tx).map_err(|_| "Could not update open ledger estimates.")?;
    store::put(&tx, "maintenance", MIGRATION, &true)
        .map_err(|_| "Could not save ledger maintenance state.")?;
    tx.commit()?;
    Ok(())
}

fn repair(db: &Connection) -> crate::server::Result<()> {
    for mut row in store::list::<Bet>(db, "bet")? {
        if let Some(corrected) = corrected_estimate(&row.value) {
            row.value.expected_pence = Some(corrected);
            store::put(db, "bet", &row.id, &row.value)?;
        }
    }
    Ok(())
}

fn corrected_estimate(bet: &Bet) -> Option<i64> {
    if bet.archived || bet.settlement.is_some() || bet.mode == Mode::Manual {
        return None;
    }
    let prices = bet.prices?;
    if prices.mode != bet.mode {
        return None;
    }
    let previous = previous_expected_pence(prices).ok()?;
    if bet.expected_pence != Some(previous) {
        return None;
    }
    let corrected = calculate(prices).ok()?.expected_pence;
    (corrected != previous).then_some(corrected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repairs_only_matching_open_estimates() {
        let mut bet = json!({
            "book": "test", "event": "Test match", "selection": "Home",
            "mode": "qualifying", "logged_at": "2026-12-10T00:00:00Z", "expected_pence": -71,
            "exchange": "smarkets",
            "prices": {"mode":"qualifying", "stake":1, "back":1.01, "lay":3.5, "commission":0}
        });
        assert_eq!(
            corrected_estimate(&serde_json::from_value(bet.clone()).unwrap()),
            Some(-72)
        );
        bet["settlement"] = json!({"net_pence":-71, "date":"2026-12-10"});
        assert_eq!(
            corrected_estimate(&serde_json::from_value(bet.clone()).unwrap()),
            None
        );
        bet["settlement"] = serde_json::Value::Null;
        bet["expected_pence"] = json!(-81);
        assert_eq!(
            corrected_estimate(&serde_json::from_value(bet).unwrap()),
            None
        );
    }
}
