//! ============================================================================
//! Module:      crate::odds::accas::combinations
//! Purpose:     Rank distinct-fixture accumulators by combined decimal odds gap.
//! Details:     Search close legs first, retain only the best requested rows and
//!              report incomplete searches when the work budget is exhausted.
//! ============================================================================

use std::cmp::Ordering;

use serde::Serialize;

use crate::{
    calculator::{Mode, Prices, boosted_odds, calculate, pence},
    calculators::{
        AccaCalcInput, AccaLegInput, AccaLegPlan, MoneyBackScope, calculate_acca,
        score_acca_money_back,
    },
};

use super::{AccaRules, Leg, gap};

const MAX_VISITS: usize = 5_000_000;
const MIN_SEQUENTIAL_GAP_MINUTES: i64 = 120;

#[derive(Serialize)]
pub(super) struct AccaMoneyBack {
    pub refund_amount: f64,
    pub retention_pct: f64,
    pub refund_value: f64,
    pub p_all_win_pct: f64,
    pub p_one_loss_pct: f64,
    pub no_lay_ev_pence: i64,
    pub lock_in_profit_pence: i64,
    pub standard_seq_profit_pence: i64,
    pub sequential_ok: bool,
    pub legs_plan: Vec<AccaLegPlan>,
}

#[derive(Serialize)]
pub(super) struct AccaBoost {
    pub boost_pct: f64,
    pub boosted_back: f64,
    pub sequential_profit_pence: i64,
    pub combined_profit_pence: i64,
    pub sequential_ok: bool,
    pub legs_plan: Vec<AccaLegPlan>,
}

#[derive(Serialize)]
pub(super) struct Acca {
    legs: Vec<Leg>,
    back: f64,
    lay_product: f64,
    gap: f64,
    mapped_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    money_back: Option<AccaMoneyBack>,
    #[serde(skip_serializing_if = "Option::is_none")]
    boost: Option<AccaBoost>,
    #[serde(skip)]
    unchecked: usize,
}

impl Acca {
    /// Returns the unboosted combined decimal back odds of this accumulator.
    pub(super) fn back(&self) -> f64 {
        self.back
    }
}

struct Finder<'a> {
    input: &'a AccaRules,
    limit: usize,
    visits_left: usize,
    monotone: bool,
    best: Vec<Acca>,
}

/// Compare eligible quotes up to the configured result limit.
/// Returns the closest combinations and whether the search ended early.
pub(super) fn closest(mut quotes: Vec<Leg>, input: &AccaRules, limit: usize) -> (Vec<Acca>, bool) {
    quotes.sort_by(|a, b| {
        gap(a.back, a.lay)
            .total_cmp(&gap(b.back, b.lay))
            .then_with(|| a.available.is_none().cmp(&b.available.is_none()))
            .then_with(|| a.fixture.starts_at.cmp(&b.fixture.starts_at))
            .then_with(|| a.fixture.id.cmp(&b.fixture.id))
            .then_with(|| a.selection.cmp(&b.selection))
    });
    // A crossed price can cancel an earlier spread. Only prune partial gaps
    // when every remaining multiplication moves the products further apart.
    let monotone = quotes.iter().all(|leg| leg.lay >= leg.back)
        || quotes.iter().all(|leg| leg.lay <= leg.back);
    let mut finder = Finder {
        input,
        limit,
        visits_left: MAX_VISITS,
        monotone,
        best: Vec::with_capacity(limit),
    };
    let mut picked = Vec::with_capacity(input.legs);
    let complete = finder.extend(&quotes, &mut picked, 1.0, 1.0);
    (finder.best, !complete)
}

impl Finder<'_> {
    /// Extend a partial product using only earlier quotes to avoid permutations.
    /// Depth is bounded by the validated leg count. False signals an exhausted budget.
    fn extend<'a>(
        &mut self,
        pool: &'a [Leg],
        picked: &mut Vec<&'a Leg>,
        back: f64,
        lay: f64,
    ) -> bool {
        let needed = self.input.legs.saturating_sub(picked.len());
        for (index, leg) in pool.iter().enumerate().skip(needed.saturating_sub(1)) {
            if self.visits_left == 0 {
                return false;
            }
            self.visits_left -= 1;
            let cutoff = self.cutoff();
            if self.monotone && gap(leg.back, leg.lay) > cutoff {
                break;
            }
            if picked
                .iter()
                .any(|other| other.feed != leg.feed || other.fixture.id == leg.fixture.id)
            {
                continue;
            }
            let next_back = back * leg.back;
            let next_lay = lay * leg.lay;
            if self.monotone && gap(next_back, next_lay) > cutoff {
                continue;
            }
            picked.push(leg);
            if needed == 1 {
                self.consider(picked, next_back, next_lay);
            } else if let Some(earlier) = pool.get(..index)
                && !self.extend(earlier, picked, next_back, next_lay)
            {
                return false;
            }
            picked.pop();
        }
        true
    }

    /// Tighten the requested maximum once all result slots have been filled.
    fn cutoff(&self) -> f64 {
        let maximum = self.input.max_gap.unwrap_or(f64::INFINITY);
        if self.best.len() == self.limit
            && let Some(last) = self.best.last()
        {
            return maximum.min(last.gap);
        }
        maximum
    }

    /// Keep qualifying products in gap order, favouring known depth on ties.
    /// Clone and order legs by kickoff only when the row will be displayed.
    fn consider(&mut self, picked: &[&Leg], back: f64, lay_product: f64) {
        let difference = gap(back, lay_product);
        if difference > self.cutoff()
            || (back < self.input.min_combined && gap(back, self.input.min_combined) > 0.0)
        {
            return;
        }
        let unchecked = picked.iter().filter(|leg| leg.available.is_none()).count();
        let position = self.best.partition_point(|row| {
            row.gap
                .total_cmp(&difference)
                .then(row.unchecked.cmp(&unchecked))
                != Ordering::Greater
        });
        if position >= self.limit {
            return;
        }
        if self.best.len() == self.limit {
            self.best.pop();
        }
        let mut legs: Vec<Leg> = picked.iter().copied().cloned().collect();
        legs.sort_by_key(|leg| leg.fixture.starts_at);
        self.best.insert(
            position,
            Acca {
                mapped_from: legs.first().and_then(|leg| leg.mapped_from.clone()),
                legs,
                back,
                lay_product,
                gap: difference,
                money_back: None,
                boost: None,
                unchecked,
            },
        );
    }
}

/// Checks whether kickoff-ordered legs are separated by at least 2 hours for sequential laying.
fn is_sequential(legs: &[Leg]) -> bool {
    legs.windows(2).all(|pair| {
        (pair[1].fixture.starts_at - pair[0].fixture.starts_at).num_minutes()
            >= MIN_SEQUENTIAL_GAP_MINUTES
    })
}

struct MoneyBackFinder<'a> {
    input: &'a AccaRules,
    limit: usize,
    visits_left: usize,
    stake: f64,
    commission: f64,
    mb: MoneyBackScope,
    refund_value_exact: f64,
    best: Vec<Acca>,
}

/// Rank distinct-fixture accumulators by highest Acca Insurance lock-in profit and no-lay EV.
pub(super) fn best_money_back(
    mut quotes: Vec<Leg>,
    input: &AccaRules,
    limit: usize,
    stake: f64,
    commission: f64,
    mb: MoneyBackScope,
) -> (Vec<Acca>, bool) {
    // Prefer tight relative spreads and shorter odds first (highest 1-loss refund efficiency).
    quotes.sort_by(|a, b| {
        let ratio_a = a.lay / a.back;
        let ratio_b = b.lay / b.back;
        ratio_a
            .total_cmp(&ratio_b)
            .then_with(|| a.lay.total_cmp(&b.lay))
            .then_with(|| a.available.is_none().cmp(&b.available.is_none()))
            .then_with(|| a.fixture.starts_at.cmp(&b.fixture.starts_at))
            .then_with(|| a.fixture.id.cmp(&b.fixture.id))
            .then_with(|| a.selection.cmp(&b.selection))
    });
    let mut finder = MoneyBackFinder {
        input,
        limit,
        visits_left: MAX_VISITS,
        stake,
        commission,
        mb,
        refund_value_exact: mb.refund_amount * (mb.retention_pct / 100.0),
        best: Vec::with_capacity(limit),
    };
    let mut picked = Vec::with_capacity(input.legs);
    let complete = finder.extend(&quotes, &mut picked, 1.0, 1.0);
    (finder.best, !complete)
}

impl MoneyBackFinder<'_> {
    fn extend<'a>(
        &mut self,
        pool: &'a [Leg],
        picked: &mut Vec<&'a Leg>,
        back: f64,
        lay: f64,
    ) -> bool {
        let needed = self.input.legs.saturating_sub(picked.len());
        for (index, leg) in pool.iter().enumerate().skip(needed.saturating_sub(1)) {
            if self.visits_left == 0 {
                return false;
            }
            self.visits_left -= 1;
            if picked.iter().any(|other| {
                other.feed != leg.feed
                    || other.fixture.id == leg.fixture.id
                    || (self.mb.sequential_only
                        && (other.fixture.starts_at - leg.fixture.starts_at)
                            .num_minutes()
                            .abs()
                            < MIN_SEQUENTIAL_GAP_MINUTES)
            }) {
                continue;
            }
            let next_back = back * leg.back;
            let next_lay = lay * leg.lay;
            picked.push(leg);
            if needed == 1 {
                self.consider(picked, next_back, next_lay);
            } else if let Some(earlier) = pool.get(..index)
                && !self.extend(earlier, picked, next_back, next_lay)
            {
                return false;
            }
            picked.pop();
        }
        true
    }

    fn consider(&mut self, picked: &[&Leg], back: f64, lay_product: f64) {
        let difference = gap(back, lay_product);
        if self.input.max_gap.is_some_and(|max| difference > max)
            || (back < self.input.min_combined && gap(back, self.input.min_combined) > 0.0)
        {
            return;
        }
        // Order a tiny stack array by kickoff time for accurate sequential DP scoring.
        let mut order: Vec<&Leg> = picked.to_vec();
        order.sort_by_key(|leg| leg.fixture.starts_at);
        let pairs: Vec<(f64, f64)> = order.iter().map(|leg| (leg.back, leg.lay)).collect();
        let (lock_in, no_lay_ev) =
            score_acca_money_back(&pairs, self.stake, self.commission, self.refund_value_exact);
        let unchecked = order.iter().filter(|leg| leg.available.is_none()).count();

        let position = self.best.partition_point(|row| {
            let row_lock = row
                .money_back
                .as_ref()
                .map_or(i64::MIN, |m| m.lock_in_profit_pence);
            let row_ev = row
                .money_back
                .as_ref()
                .map_or(i64::MIN, |m| m.no_lay_ev_pence);
            lock_in
                .cmp(&row_lock)
                .then_with(|| no_lay_ev.cmp(&row_ev))
                .then_with(|| row.unchecked.cmp(&unchecked))
                .then_with(|| row.gap.total_cmp(&difference))
                != Ordering::Greater
        });
        if position >= self.limit {
            return;
        }

        let legs: Vec<Leg> = order.into_iter().cloned().collect();
        let calc_input = AccaCalcInput {
            stake: self.stake,
            commission: self.commission,
            refund_amount: self.mb.refund_amount,
            retention_pct: self.mb.retention_pct,
            legs: legs
                .iter()
                .map(|leg| AccaLegInput {
                    label: Some(leg.selection.clone()),
                    back: leg.back,
                    lay: leg.lay,
                })
                .collect(),
        };
        let Ok(calc) = calculate_acca(&calc_input) else {
            return;
        };
        if self.best.len() == self.limit {
            self.best.pop();
        }
        let sequential_ok = is_sequential(&legs);
        self.best.insert(
            position,
            Acca {
                mapped_from: legs.first().and_then(|leg| leg.mapped_from.clone()),
                legs,
                back,
                lay_product,
                gap: difference,
                money_back: Some(AccaMoneyBack {
                    refund_amount: calc.refund_amount,
                    retention_pct: calc.retention_pct,
                    refund_value: calc.refund_value,
                    p_all_win_pct: calc.p_all_win_pct,
                    p_one_loss_pct: calc.p_one_loss_pct,
                    no_lay_ev_pence: calc.no_lay_ev_pence,
                    lock_in_profit_pence: calc.lock_in_profit_pence,
                    standard_seq_profit_pence: calc.standard_seq_profit_pence,
                    sequential_ok,
                    legs_plan: calc.legs,
                }),
                boost: None,
                unchecked,
            },
        );
    }
}

struct BoostedFinder<'a> {
    input: &'a AccaRules,
    limit: usize,
    visits_left: usize,
    stake: f64,
    commission: f64,
    rate: f64,
    boost_pct: f64,
    best: Vec<Acca>,
}

/// Rounds a non-negative pound stake to nearest whole penny.
fn round2_money(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 0.0;
    }
    (value * 100.0 + 0.5).floor() / 100.0
}

/// Rank distinct-fixture accumulators to maximise guaranteed profit under a percentage profit boost.
///
/// Sorts candidate legs by highest per-leg exchange efficiency `(back * (1 - rate)) / (lay - rate)`
/// and higher decimal back odds first, then evaluates exact backwards-induction sequential profit
/// `stake * boosted_back * prod((1 - rate) / (lay_k - rate)) - stake` for every valid combination.
pub(super) fn best_boosted(
    mut quotes: Vec<Leg>,
    input: &AccaRules,
    limit: usize,
    stake: f64,
    commission: f64,
    boost_pct: f64,
) -> (Vec<Acca>, bool) {
    let rate = commission / 100.0;
    quotes.sort_by(|a, b| {
        let eff_a = (a.back * (1.0 - rate)) / (a.lay - rate);
        let eff_b = (b.back * (1.0 - rate)) / (b.lay - rate);
        eff_b
            .total_cmp(&eff_a)
            .then_with(|| b.back.total_cmp(&a.back))
            .then_with(|| a.available.is_none().cmp(&b.available.is_none()))
            .then_with(|| a.fixture.starts_at.cmp(&b.fixture.starts_at))
            .then_with(|| a.fixture.id.cmp(&b.fixture.id))
            .then_with(|| a.selection.cmp(&b.selection))
    });
    let mut finder = BoostedFinder {
        input,
        limit,
        visits_left: MAX_VISITS,
        stake,
        commission,
        rate,
        boost_pct,
        best: Vec::with_capacity(limit),
    };
    let mut picked = Vec::with_capacity(input.legs);
    let complete = finder.extend(&quotes, &mut picked, 1.0, 1.0, 1.0);
    (finder.best, !complete)
}

impl BoostedFinder<'_> {
    fn extend<'a>(
        &mut self,
        pool: &'a [Leg],
        picked: &mut Vec<&'a Leg>,
        back: f64,
        lay: f64,
        seq_factor: f64,
    ) -> bool {
        let needed = self.input.legs.saturating_sub(picked.len());
        for (index, leg) in pool.iter().enumerate().skip(needed.saturating_sub(1)) {
            if self.visits_left == 0 {
                return false;
            }
            self.visits_left -= 1;
            if picked
                .iter()
                .any(|other| other.feed != leg.feed || other.fixture.id == leg.fixture.id)
            {
                continue;
            }
            let next_back = back * leg.back;
            let next_lay = lay * leg.lay;
            let next_seq_factor = seq_factor * ((1.0 - self.rate) / (leg.lay - self.rate));
            picked.push(leg);
            if needed == 1 {
                self.consider(picked, next_back, next_lay, next_seq_factor);
            } else if let Some(earlier) = pool.get(..index)
                && !self.extend(earlier, picked, next_back, next_lay, next_seq_factor)
            {
                return false;
            }
            picked.pop();
        }
        true
    }

    fn consider(&mut self, picked: &[&Leg], back: f64, lay_product: f64, seq_factor: f64) {
        let difference = gap(back, lay_product);
        if self.input.max_gap.is_some_and(|max| difference > max)
            || (back < self.input.min_combined && gap(back, self.input.min_combined) > 0.0)
        {
            return;
        }
        let eff_back = boosted_odds(back, self.boost_pct);
        let seq_profit_pence = pence(self.stake * eff_back * seq_factor - self.stake);
        let combined_profit_pence = calculate(Prices {
            back,
            lay: lay_product,
            stake: self.stake,
            commission: self.commission,
            mode: Mode::Boost,
            stake_returned: false,
            boost_pct: self.boost_pct,
        })
        .map_or(seq_profit_pence, |calc| calc.expected_pence);
        let unchecked = picked.iter().filter(|leg| leg.available.is_none()).count();

        let position = self.best.partition_point(|row| {
            let row_seq = row
                .boost
                .as_ref()
                .map_or(i64::MIN, |b| b.sequential_profit_pence);
            let row_comb = row
                .boost
                .as_ref()
                .map_or(i64::MIN, |b| b.combined_profit_pence);
            seq_profit_pence
                .cmp(&row_seq)
                .then_with(|| combined_profit_pence.cmp(&row_comb))
                .then_with(|| row.unchecked.cmp(&unchecked))
                .then_with(|| row.gap.total_cmp(&difference))
                != Ordering::Greater
        });
        if position >= self.limit {
            return;
        }

        let mut legs: Vec<Leg> = picked.iter().copied().cloned().collect();
        legs.sort_by_key(|leg| leg.fixture.starts_at);
        let sequential_ok = is_sequential(&legs);

        // Build backwards-induction sequential lay plan for the boosted payout.
        let n = legs.len();
        let mut lay_stakes = vec![0.0_f64; n];
        let mut target = self.stake * eff_back;
        for idx in (0..n).rev() {
            let raw_lay = (target / (legs[idx].lay - self.rate)).max(0.0);
            lay_stakes[idx] = round2_money(raw_lay);
            target = raw_lay * (1.0 - self.rate);
        }
        let legs_plan = legs
            .iter()
            .enumerate()
            .map(|(idx, leg)| {
                let lay0 = lay_stakes[idx];
                AccaLegPlan {
                    label: leg.selection.clone(),
                    back: leg.back,
                    lay: leg.lay,
                    lay_if_0_losses: lay0,
                    liability_if_0_losses: round2_money(lay0 * (leg.lay - 1.0)),
                    lay_if_1_loss: 0.0,
                    liability_if_1_loss: 0.0,
                }
            })
            .collect();

        if self.best.len() == self.limit {
            self.best.pop();
        }
        self.best.insert(
            position,
            Acca {
                mapped_from: legs.first().and_then(|leg| leg.mapped_from.clone()),
                legs,
                back,
                lay_product,
                gap: difference,
                money_back: None,
                boost: Some(AccaBoost {
                    boost_pct: self.boost_pct,
                    boosted_back: (eff_back * 10_000.0).round() / 10_000.0,
                    sequential_profit_pence: seq_profit_pence,
                    combined_profit_pence,
                    sequential_ok,
                    legs_plan,
                }),
                unchecked,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use serde_json::json;

    use super::*;
    use crate::ledger::Fixture;

    /// Build a saved selection with known liquidity on the same bookmaker feed.
    fn leg(id: &str, back: f64, lay: f64) -> Leg {
        Leg {
            fixture: Fixture {
                id: id.into(),
                league: "soccer_epl".into(),
                starts_at: Utc::now(),
            },
            event: id.into(),
            selection: "Home".into(),
            back,
            lay,
            available: Some(25.0),
            feed: "coral".into(),
            mapped_from: None,
        }
    }

    #[test]
    fn crossed_prices_can_cancel_a_spread_outside_the_singles_cutoff() {
        let request = serde_json::from_value(json!({
            "legs": 2, "max_gap": 0.0, "min_combined": 6.0
        }))
        .unwrap();
        let quotes = vec![
            leg("a", 2.0, 2.01),
            leg("b", 1.5, 1.51),
            leg("c", 2.0, 2.4),
            leg("d", 3.0, 2.5),
        ];
        let (best, limited) = closest(quotes, &request, 1);
        assert!(!limited);
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].back, 6.0);
        assert_eq!(best[0].lay_product, 6.0);
        assert_eq!(best[0].gap, 0.0);
    }

    #[test]
    fn never_combine_two_outcomes_of_one_fixture_or_mix_feeds() {
        let request = serde_json::from_value(json!({"legs": 2})).unwrap();
        let mut away = leg("a", 2.0, 2.0);
        away.selection = "Away".into();
        let mut mapped = leg("b", 2.0, 2.0);
        mapped.feed = "skybet".into();
        let quotes = vec![leg("a", 2.0, 2.0), away, mapped, leg("c", 1.5, 1.6)];
        let (best, _) = closest(quotes, &request, 10);
        assert_eq!(best.len(), 2);
        assert!(best.iter().all(|row| row.gap == 0.2));
    }

    #[test]
    fn rank_complete_products_before_limiting_and_prefer_known_depth_on_ties() {
        let request = serde_json::from_value(json!({"legs": 2})).unwrap();
        let mut unknown = leg("a", 8.0, 8.0);
        unknown.available = None;
        let quotes = vec![
            unknown,
            leg("b", 2.0, 2.01),
            leg("c", 1.5, 1.52),
            leg("d", 1.97, 2.0),
        ];
        let (best, _) = closest(quotes, &request, 2);
        assert_eq!(best.len(), 2);
        assert_eq!(best[0].gap, 0.0552);
        assert_eq!(best[1].gap, 0.08);
        assert_eq!(best[1].unchecked, 0);
    }

    #[test]
    fn money_back_acca_finder_ranks_by_lock_in_profit_and_checks_sequential() {
        let request = serde_json::from_value(json!({"legs": 3})).unwrap();
        let now = Utc::now();
        let mut l1 = leg("a", 1.5, 1.52);
        l1.fixture.starts_at = now + chrono::Duration::hours(2);
        let mut l2 = leg("b", 1.6, 1.62);
        l2.fixture.starts_at = now + chrono::Duration::hours(5);
        let mut l3 = leg("c", 1.7, 1.72);
        l3.fixture.starts_at = now + chrono::Duration::hours(8);
        let mut overlap = leg("d", 1.4, 1.41);
        overlap.fixture.starts_at = now + chrono::Duration::hours(2);

        let mb = MoneyBackScope {
            refund_amount: 10.0,
            retention_pct: 75.0,
            trigger_probability_pct: None,
            sequential_only: true,
        };
        let (best, _) = best_money_back(vec![l1, l2, l3, overlap], &request, 5, 10.0, 2.0, mb);
        assert_eq!(best.len(), 2);
        assert!(best.iter().all(|row| row.money_back.as_ref().unwrap().sequential_ok));
        assert!(best[0].money_back.as_ref().unwrap().lock_in_profit_pence > 0);
        assert!(
            best[0].money_back.as_ref().unwrap().lock_in_profit_pence
                >= best[1].money_back.as_ref().unwrap().lock_in_profit_pence
        );
    }

    #[test]
    fn boosted_acca_finder_maximises_profit_and_builds_sequential_plan() {
        let request = serde_json::from_value(json!({"legs": 3})).unwrap();
        let now = Utc::now();
        let mk = |id: &str, h: i64, b: f64, l: f64| {
            let mut item = leg(id, b, l);
            item.fixture.starts_at = now + chrono::Duration::hours(h);
            item
        };
        let quotes = vec![
            mk("low1", 2, 1.2, 1.21),
            mk("low2", 5, 1.2, 1.21),
            mk("low3", 8, 1.2, 1.21),
            mk("hi1", 11, 2.1, 2.14),
            mk("hi2", 14, 2.1, 2.14),
            mk("hi3", 17, 2.1, 2.14),
            mk("bad1", 20, 3.0, 3.8),
        ];
        let (closest_accas, _) = closest(quotes.clone(), &request, 1);
        let (best, _) = best_boosted(quotes, &request, 5, 10.0, 2.0, 25.0);
        assert!(!best.is_empty());
        assert!(!closest_accas.is_empty());
        let top_ids: Vec<&str> = best[0].legs.iter().map(|l| l.fixture.id.as_str()).collect();
        // Never picks the wide-spread leg or the tiny-profit low-odds-only treble.
        assert!(!top_ids.contains(&"bad1"));
        assert_ne!(top_ids, vec!["low1", "low2", "low3"]);
        let boost = best[0].boost.as_ref().unwrap();
        assert!(boost.sequential_ok);
        assert!(boost.sequential_profit_pence > 100);
        // Strictly beats the closest-gap treble's boosted profit.
        let closest_back = boosted_odds(closest_accas[0].back, 25.0);
        let closest_seq_factor: f64 = closest_accas[0]
            .legs
            .iter()
            .map(|l| (1.0 - 0.02) / (l.lay - 0.02))
            .product();
        let closest_profit = pence(10.0 * closest_back * closest_seq_factor - 10.0);
        assert!(boost.sequential_profit_pence > closest_profit);
        assert_eq!(boost.legs_plan.len(), 3);
        assert!(boost.legs_plan.iter().all(|plan| plan.lay_if_0_losses > 0.0));
        assert!(
            boost.sequential_profit_pence
                >= best[1].boost.as_ref().unwrap().sequential_profit_pence
        );
    }
}
