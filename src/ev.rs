//! ============================================================================
//! Module:      crate::ev
//! Purpose:     Empirical offer expected-value (EV) modelling and validation.
//! Details:     Computes personal qualifying loss rates and free-bet retention
//!              rates by bet type (single vs accumulator, SNR vs SR) from the
//!              user's own bet log, calculates true expected value for linked
//!              offers, and removes negative-EV to-dos atomically.
//! ============================================================================

use std::collections::BTreeMap;

use axum::{Json, extract::State};
use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;

use crate::{
    calculator::{Mode, pence},
    ledger::Bet,
    server::{Result, Shared},
    settings::{self, Settings},
    store::{self, Row},
    tasks::{Format, Task},
};

/// Minimum historical bets required in a bet-type bucket before overriding the default rate.
const MIN_BUCKET_SAMPLES: usize = 3;

/// Default qualifying loss rate for singles (-5.0% of stake).
const DEFAULT_QUAL_SINGLE_RATE: f64 = -0.05;
/// Default qualifying loss rate for accumulators (-12.0% of stake).
const DEFAULT_QUAL_ACCA_RATE: f64 = -0.12;
/// Default free-bet SNR extraction rate for singles (+75.0% of free bet stake).
const DEFAULT_FREE_SINGLE_SNR_RATE: f64 = 0.75;
/// Default free-bet SR extraction rate for singles (+95.0% of free bet stake).
const DEFAULT_FREE_SINGLE_SR_RATE: f64 = 0.95;
/// Default free-bet extraction rate for accumulators (+65.0% of free bet stake).
const DEFAULT_FREE_ACCA_RATE: f64 = 0.65;

/// Empirical rate for a single bet-type bucket (`rate` = expected profit per £1 staked).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BucketRate {
    /// Expected return per £1 staked (e.g. `-0.05` = -5% qualifying loss, `+0.75` = +75% free bet retention).
    pub rate: f64,
    /// Human-readable percentage (`rate * 100.0`, rounded to 2 d.p.).
    pub rate_pct: f64,
    /// Number of historical bets observed in this bucket.
    pub sample_size: usize,
    /// Total historical stake in integer pence across those bets.
    pub total_stake_pence: i64,
    /// Total historical P&L in integer pence across those bets.
    pub total_net_pence: i64,
    /// `true` when derived from the user's own history (`sample_size >= 3`); `false` when using default fallback.
    pub from_history: bool,
}

impl BucketRate {
    fn from_totals(
        sample_size: usize,
        total_stake_pence: i64,
        total_net_pence: i64,
        default_rate: f64,
        min_rate: f64,
        max_rate: f64,
    ) -> Self {
        let (rate, from_history) = if sample_size >= MIN_BUCKET_SAMPLES && total_stake_pence > 0 {
            let empirical = (total_net_pence as f64 / total_stake_pence as f64).clamp(min_rate, max_rate);
            (empirical, true)
        } else {
            (default_rate, false)
        };
        let rate_pct = (rate * 10_000.0).round() / 100.0;
        Self {
            rate,
            rate_pct,
            sample_size,
            total_stake_pence,
            total_net_pence,
            from_history,
        }
    }
}

/// Complete set of empirical (or fallback) rates by bet type derived from the user's bet log.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct HistoricalRates {
    pub qualifying_single: BucketRate,
    pub qualifying_acca: BucketRate,
    pub freebet_single_snr: BucketRate,
    pub freebet_single_sr: BucketRate,
    pub freebet_acca: BucketRate,
    pub min_ev_threshold: f64,
    pub auto_prune: bool,
}

impl Default for HistoricalRates {
    fn default() -> Self {
        Self::from_bets(&[])
    }
}

impl HistoricalRates {
    /// Loads all bets and EV settings from SQLite and computes personal historical rates by bet type.
    pub fn load(db: &Connection) -> Result<Self> {
        let bets = store::list::<Bet>(db, "bet")?;
        let cfg = settings::read(db)?;
        Ok(Self::from_bets_with_settings(&bets, cfg))
    }

    /// Computes per-bet-type empirical loss/extraction rates using default fallback percentages.
    pub fn from_bets(bets: &[Row<Bet>]) -> Self {
        Self::from_bets_with_settings(bets, Settings::default())
    }

    /// Computes per-bet-type empirical loss/extraction rates using Settings fallbacks and threshold.
    pub fn from_bets_with_settings(bets: &[Row<Bet>], cfg: Settings) -> Self {
        #[derive(Default)]
        struct Acc {
            count: usize,
            stake_pence: i64,
            net_pence: i64,
        }
        impl Acc {
            fn push(&mut self, stake_p: i64, net_p: i64) {
                self.count = self.count.saturating_add(1);
                self.stake_pence = self.stake_pence.saturating_add(stake_p);
                self.net_pence = self.net_pence.saturating_add(net_p);
            }
        }

        let mut qs = Acc::default();
        let mut qa = Acc::default();
        let mut fs_snr = Acc::default();
        let mut fs_sr = Acc::default();
        let mut fa = Acc::default();

        for row in bets {
            let bet = &row.value;
            if bet.mode == Mode::Manual {
                continue;
            }
            let (Some(stake), Some(net_p)) = (bet.stake_pounds(), bet.effective_pence()) else {
                continue;
            };
            let stake_p = pence(stake);
            if stake_p <= 0 {
                continue;
            }
            match (bet.mode, bet.is_acca(), bet.is_stake_returned()) {
                (Mode::Qualifying, false, _) => qs.push(stake_p, net_p),
                (Mode::Qualifying, true, _) => qa.push(stake_p, net_p),
                (Mode::Freebet, false, false) => fs_snr.push(stake_p, net_p),
                (Mode::Freebet, false, true) => fs_sr.push(stake_p, net_p),
                (Mode::Freebet, true, _) => fa.push(stake_p, net_p),
                (Mode::Boost | Mode::Manual, _, _) => {}
            }
        }

        let fallback_qual_single = if cfg.ev_qualifying_loss_pct.is_finite() {
            -(cfg.ev_qualifying_loss_pct.clamp(0.0, 50.0) / 100.0)
        } else {
            DEFAULT_QUAL_SINGLE_RATE
        };
        let fallback_free_snr = if cfg.ev_freebet_snr_pct.is_finite() {
            cfg.ev_freebet_snr_pct.clamp(10.0, 100.0) / 100.0
        } else {
            DEFAULT_FREE_SINGLE_SNR_RATE
        };
        let min_ev_threshold = if cfg.ev_min_threshold.is_finite() {
            cfg.ev_min_threshold.clamp(-100.0, 1_000.0)
        } else {
            0.0
        };

        Self {
            qualifying_single: BucketRate::from_totals(
                qs.count,
                qs.stake_pence,
                qs.net_pence,
                fallback_qual_single,
                -0.50,
                0.10,
            ),
            qualifying_acca: BucketRate::from_totals(
                qa.count,
                qa.stake_pence,
                qa.net_pence,
                DEFAULT_QUAL_ACCA_RATE,
                -0.60,
                0.10,
            ),
            freebet_single_snr: BucketRate::from_totals(
                fs_snr.count,
                fs_snr.stake_pence,
                fs_snr.net_pence,
                fallback_free_snr,
                0.10,
                1.00,
            ),
            freebet_single_sr: BucketRate::from_totals(
                fs_sr.count,
                fs_sr.stake_pence,
                fs_sr.net_pence,
                DEFAULT_FREE_SINGLE_SR_RATE,
                0.30,
                1.10,
            ),
            freebet_acca: BucketRate::from_totals(
                fa.count,
                fa.stake_pence,
                fa.net_pence,
                DEFAULT_FREE_ACCA_RATE,
                0.10,
                1.00,
            ),
            min_ev_threshold,
            auto_prune: cfg.ev_auto_prune,
        }
    }

    /// Returns the expected-return bucket for a single bet component.
    pub fn bucket_for(&self, mode: Mode, format: Format, stake_returned: bool) -> BucketRate {
        match (mode, format, stake_returned) {
            (Mode::Qualifying, Format::Single, _) => self.qualifying_single,
            (Mode::Qualifying, Format::Accumulator, _) => self.qualifying_acca,
            (Mode::Freebet, Format::Single, false) => self.freebet_single_snr,
            (Mode::Freebet, Format::Single, true) => self.freebet_single_sr,
            (Mode::Freebet, Format::Accumulator, _) => self.freebet_acca,
            (Mode::Boost | Mode::Manual, _, _) => BucketRate::from_totals(0, 0, 0, 0.0, 0.0, 0.0),
        }
    }
}

/// One qualifying or free-bet component inside an offer being evaluated for EV.
#[derive(Clone, Copy, Debug)]
pub struct BetLegSpec {
    pub mode: Mode,
    pub format: Format,
    pub stake: Option<f64>,
    pub stake_returned: bool,
}

/// Calculated true expected value for an offer (or linked to-do group).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OfferEv {
    /// Whether all legs had known stakes so EV is mathematically conclusive.
    pub evaluable: bool,
    /// Expected qualifying cost/profit in signed integer pence (typically negative).
    pub expected_qual_pence: i64,
    /// Expected free-bet return in signed integer pence (typically positive).
    pub expected_free_pence: i64,
    /// Combined true expected value (`expected_qual_pence + expected_free_pence`).
    pub true_ev_pence: i64,
    /// Combined true expected value in pounds.
    pub true_ev: f64,
    /// `true` when `evaluable` and `true_ev_pence > 0` (or when not evaluable yet).
    pub profitable: bool,
    /// Qualifying rate percentage applied (if any qualifying leg present).
    pub qual_rate_pct: Option<f64>,
    /// Free-bet retention rate percentage applied (if any free-bet leg present).
    pub free_rate_pct: Option<f64>,
}

/// Evaluates the true expected value of an offer given the user's `rates` and planned bets.
pub fn evaluate_offer(rates: &HistoricalRates, legs: &[BetLegSpec]) -> OfferEv {
    let mut expected_qual_pence: i64 = 0;
    let mut expected_free_pence: i64 = 0;
    let mut qual_rate_pct: Option<f64> = None;
    let mut free_rate_pct: Option<f64> = None;
    let mut has_free = false;
    let mut missing_stake = false;

    for leg in legs {
        let bucket = rates.bucket_for(leg.mode, leg.format, leg.stake_returned);
        let Some(stake) = leg.stake.filter(|s| s.is_finite() && *s > 0.0) else {
            missing_stake = true;
            continue;
        };
        let expected = (pence(stake) as f64 * bucket.rate).round() as i64;
        match leg.mode {
            Mode::Qualifying => {
                qual_rate_pct = Some(bucket.rate_pct);
                expected_qual_pence = expected_qual_pence.saturating_add(expected);
            }
            Mode::Freebet => {
                has_free = true;
                free_rate_pct = Some(bucket.rate_pct);
                expected_free_pence = expected_free_pence.saturating_add(expected);
            }
            Mode::Boost | Mode::Manual => {}
        }
    }

    // Only conclusive when every leg has a known stake and a free-bet reward leg is present.
    // A standalone unlinked qualifying bet without a reward is flagged as non-evaluable rather than auto-deleted.
    let evaluable = !missing_stake && has_free;
    let true_ev_pence = expected_qual_pence.saturating_add(expected_free_pence);
    let min_pence = pence(rates.min_ev_threshold);
    let profitable = !evaluable
        || if min_pence == 0 {
            true_ev_pence > 0
        } else {
            true_ev_pence >= min_pence
        };

    OfferEv {
        evaluable,
        expected_qual_pence,
        expected_free_pence,
        true_ev_pence,
        true_ev: true_ev_pence as f64 / 100.0,
        profitable,
        qual_rate_pct,
        free_rate_pct,
    }
}

/// Convenience helper for evaluating a uniform qualifying + free-bet offer batch.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_batch(
    rates: &HistoricalRates,
    qual_count: u8,
    qual_stake: Option<f64>,
    qual_format: Format,
    free_count: u8,
    free_stake: Option<f64>,
    free_format: Format,
    stake_returned: bool,
) -> OfferEv {
    let mut legs = Vec::with_capacity(usize::from(qual_count) + usize::from(free_count));
    for _ in 0..qual_count {
        legs.push(BetLegSpec {
            mode: Mode::Qualifying,
            format: qual_format,
            stake: qual_stake,
            stake_returned: false,
        });
    }
    for _ in 0..free_count {
        legs.push(BetLegSpec {
            mode: Mode::Freebet,
            format: free_format,
            stake: free_stake,
            stake_returned,
        });
    }
    evaluate_offer(rates, &legs)
}

/// Per-offer EV evaluation summary across current pending To-dos.
#[derive(Clone, Debug, Serialize)]
pub struct PendingOfferEv {
    pub offer_group: String,
    pub title: String,
    pub book: String,
    pub task_ids: Vec<String>,
    pub ev: OfferEv,
    pub removed: bool,
}

#[derive(Debug, Serialize)]
pub struct EvReport {
    pub rates: HistoricalRates,
    pub evaluated_offers: usize,
    pub removed_offers: usize,
    pub removed_tasks: usize,
    pub offers: Vec<PendingOfferEv>,
}

/// Evaluates all pending To-dos (grouped by `offer_group`), optionally removing any negative-EV offer atomically.
pub fn inspect_or_prune_todos(db: &mut Connection, prune_negative: bool) -> Result<EvReport> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rates = HistoricalRates::load(&tx)?;
    let gubbed = crate::books::blocked_ids(&tx)?;
    let tasks: Vec<Row<Task>> = store::list::<Task>(&tx, "task")?
        .into_iter()
        .filter(|row| !gubbed.contains(&row.value.book))
        .collect();
    let logged_bets = store::list::<Bet>(&tx, "bet")?;

    // Group pending tasks by offer_group (standalone free bets form single-item groups).
    let mut groups: BTreeMap<String, Vec<&Row<Task>>> = BTreeMap::new();
    for row in &tasks {
        if let Some(ref group) = row.value.offer_group {
            groups.entry(group.clone()).or_default().push(row);
        } else if row.value.mode == Mode::Freebet {
            groups.entry(format!("task-{}", row.id)).or_default().push(row);
        }
    }

    let mut offers = Vec::with_capacity(groups.len());
    let mut removed_offers = 0usize;
    let mut removed_tasks = 0usize;

    for (group_id, rows) in groups {
        let mut legs: Vec<BetLegSpec> = Vec::new();
        // Include any already-logged qualifying/free bets in the same offer_group so EV reflects the full offer.
        for bet in &logged_bets {
            if bet.value.offer_group.as_deref() == Some(group_id.as_str()) {
                legs.push(BetLegSpec {
                    mode: bet.value.mode,
                    format: if bet.value.is_acca() {
                        Format::Accumulator
                    } else {
                        Format::Single
                    },
                    stake: bet.value.stake_pounds(),
                    stake_returned: bet.value.is_stake_returned(),
                });
            }
        }
        let mut task_ids = Vec::with_capacity(rows.len());
        let mut title = String::new();
        let mut book = String::new();
        for row in &rows {
            task_ids.push(row.id.clone());
            if title.is_empty() {
                title = row
                    .value
                    .offer_label
                    .clone()
                    .unwrap_or_else(|| row.value.title.clone());
            }
            if book.is_empty() {
                book = row.value.book.clone();
            }
            legs.push(BetLegSpec {
                mode: row.value.mode,
                format: row.value.format,
                stake: row.value.stake,
                stake_returned: row.value.plan.free_stake_returned,
            });
        }

        let ev = evaluate_offer(&rates, &legs);
        let mut removed = false;
        if prune_negative && ev.evaluable && !ev.profitable {
            for id in &task_ids {
                store::remove(&tx, "task", id)?;
                removed_tasks = removed_tasks.saturating_add(1);
            }
            removed_offers = removed_offers.saturating_add(1);
            removed = true;
        }
        offers.push(PendingOfferEv {
            offer_group: group_id,
            title,
            book,
            task_ids,
            ev,
            removed,
        });
    }

    tx.commit()?;
    Ok(EvReport {
        rates,
        evaluated_offers: offers.len(),
        removed_offers,
        removed_tasks,
        offers,
    })
}

/// HTTP handler for `GET /api/tasks/ev` and `GET /api/v1/ev`; returns personal historical rates and pending offer EVs.
pub async fn show(State(app): State<Shared>) -> Result<Json<EvReport>> {
    let mut db = app.store.open()?;
    Ok(Json(inspect_or_prune_todos(&mut db, false)?))
}

/// HTTP handler for `POST /api/tasks/validate-ev` and `POST /api/v1/todos/validate-ev`; removes negative-EV pending to-dos.
pub async fn validate_and_prune(State(app): State<Shared>) -> Result<Json<EvReport>> {
    let mut db = app.store.open()?;
    Ok(Json(inspect_or_prune_todos(&mut db, true)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculator::Prices;
    use chrono::Utc;
    use serde_json::json;

    fn mock_bet(mode: Mode, stake: f64, net_pence: i64, acca: bool, sr: bool) -> Row<Bet> {
        let mut raw = json!({
            "book": "coral",
            "event": "Match",
            "selection": "Home",
            "mode": mode,
            "logged_at": Utc::now(),
            "expected_pence": net_pence,
            "prices": if acca {
                serde_json::Value::Null
            } else {
                serde_json::to_value(Prices {
                    mode,
                    stake,
                    back: 2.0,
                    lay: 2.05,
                    commission: 2.0,
                    stake_returned: sr,
                    boost_pct: 0.0,
                }).unwrap()
            },
            "exchange": "smarkets",
        });
        if acca {
            raw["acca"] = json!({ "stake": stake, "stake_returned": sr });
        }
        Row {
            id: store::id(),
            value: serde_json::from_value(raw).unwrap(),
        }
    }

    #[test]
    fn learns_empirical_rates_and_flags_negative_ev_offers() {
        // 3 historical Qualifying Singles: £100 staked each, -£6.00 lost each => -6.0% rate.
        // 3 historical Freebet Singles (SNR): £10 each, +£7.00 made each => +70.0% rate.
        // 3 historical Qualifying Accas: £20 each, -£3.00 lost each => -15.0% rate.
        let history = vec![
            mock_bet(Mode::Qualifying, 100.0, -600, false, false),
            mock_bet(Mode::Qualifying, 100.0, -600, false, false),
            mock_bet(Mode::Qualifying, 100.0, -600, false, false),
            mock_bet(Mode::Freebet, 10.0, 700, false, false),
            mock_bet(Mode::Freebet, 10.0, 700, false, false),
            mock_bet(Mode::Freebet, 10.0, 700, false, false),
            mock_bet(Mode::Qualifying, 20.0, -300, true, false),
            mock_bet(Mode::Qualifying, 20.0, -300, true, false),
            mock_bet(Mode::Qualifying, 20.0, -300, true, false),
        ];
        let rates = HistoricalRates::from_bets(&history);
        assert!(rates.qualifying_single.from_history);
        assert_eq!(rates.qualifying_single.rate_pct, -6.0);
        assert!(rates.freebet_single_snr.from_history);
        assert_eq!(rates.freebet_single_snr.rate_pct, 70.0);
        assert!(rates.qualifying_acca.from_history);
        assert_eq!(rates.qualifying_acca.rate_pct, -15.0);

        // Bet £10 Single (-£0.60) Get £5 Free Bet (+£3.50) => +£2.90 (+290p) POSITIVE!
        let good = evaluate_batch(&rates, 1, Some(10.0), Format::Single, 1, Some(5.0), Format::Single, false);
        assert!(good.evaluable);
        assert!(good.profitable);
        assert_eq!(good.expected_qual_pence, -60);
        assert_eq!(good.expected_free_pence, 350);
        assert_eq!(good.true_ev_pence, 290);

        // Bet £50 Acca (-£7.50) Get £5 Free Bet (+£3.50) => -£4.00 (-400p) NEGATIVE!
        let bad = evaluate_batch(&rates, 1, Some(50.0), Format::Accumulator, 1, Some(5.0), Format::Single, false);
        assert!(bad.evaluable);
        assert!(!bad.profitable);
        assert_eq!(bad.expected_qual_pence, -750);
        assert_eq!(bad.expected_free_pence, 350);
        assert_eq!(bad.true_ev_pence, -400);
    }

    #[test]
    fn respects_custom_ev_fallbacks_and_min_threshold() {
        let mut cfg = Settings::default();
        cfg.ev_qualifying_loss_pct = 8.0;
        cfg.ev_freebet_snr_pct = 70.0;
        cfg.ev_min_threshold = 2.0;
        cfg.ev_auto_prune = false;

        let rates = HistoricalRates::from_bets_with_settings(&[], cfg);
        assert_eq!(rates.qualifying_single.rate_pct, -8.0);
        assert_eq!(rates.freebet_single_snr.rate_pct, 70.0);
        assert!(!rates.auto_prune);

        // Bet £20 (-£1.60) Get £5 (+£3.50) => +£1.90 (< £2.00 threshold -> not profitable).
        let below = evaluate_batch(&rates, 1, Some(20.0), Format::Single, 1, Some(5.0), Format::Single, false);
        assert_eq!(below.true_ev_pence, 190);
        assert!(!below.profitable);

        // Bet £10 (-£0.80) Get £5 (+£3.50) => +£2.70 (>= £2.00 threshold -> profitable).
        let above = evaluate_batch(&rates, 1, Some(10.0), Format::Single, 1, Some(5.0), Format::Single, false);
        assert_eq!(above.true_ev_pence, 270);
        assert!(above.profitable);
    }
}
