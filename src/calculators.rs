//! ============================================================================
//! Module:      crate::calculators
//! Purpose:     Complete suite of matched-betting calculators in integer pence.
//! Details:     Provides validated, zero-panic calculations for Standard
//!              (Underlay/Overlay), Money Back / Risk-Free, Acca Catcher
//!              (Sequential / Lock-In / Acca Insurance), Early Payout (2UP),
//!              Each Way / Extra Place, Dutching, Partial Lay, Rule 4,
//!              Odds Boost, and Bonus Rollover calculators.
//! ============================================================================

use axum::Json;
use serde::{Deserialize, Serialize};

use crate::{
    calculator::pence,
    server::{Error, Result},
    settings::valid_stake,
};

const MAX_DECIMAL_ODDS: f64 = 10_000.0;
const MAX_REFUND: f64 = 10_000.0;
const MAX_ROLLOVER_AMOUNT: f64 = 100_000.0;
const MAX_WAGERING_MULTIPLIER: f64 = 200.0;
const MIN_LEGS: usize = 2;
const MAX_LEGS: usize = 10;
const MIN_DUTCH_OUTCOMES: usize = 2;
const MAX_DUTCH_OUTCOMES: usize = 6;
const MAX_LABEL_LEN: usize = 120;

/// Checks that decimal odds lie strictly above 1.0 and within `MAX_DECIMAL_ODDS`.
fn valid_odds(value: f64) -> bool {
    value.is_finite() && value > 1.0 && value <= MAX_DECIMAL_ODDS
}

/// Checks that commission lies within `[0.0, 100.0)`.
fn valid_commission(value: f64) -> bool {
    value.is_finite() && (0.0..100.0).contains(&value)
}

/// Checks that a percentage lies within `[0.0, 100.0]`.
fn valid_pct(value: f64) -> bool {
    value.is_finite() && (0.0..=100.0).contains(&value)
}

/// Rounds a non-negative pound figure to two decimal places (nearest penny).
fn round2(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 0.0;
    }
    (value * 100.0 + 0.5).floor() / 100.0
}

/// Rounds a finite percentage or odds ratio to two decimal places.
fn round2_signed(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 100.0).round() / 100.0
}

/// Converts pence back to pounds for JSON display.
fn pounds(amount_pence: i64) -> f64 {
    amount_pence as f64 / 100.0
}

/// Sanitized short label for display in tables.
fn clean_label(raw: Option<&str>, fallback: String) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed.chars().take(MAX_LABEL_LEN).collect()
    }
}

// ---------------------------------------------------------------------------
// Shared Money Back Scope Parameters (also used by Singles & Accas Finders)
// ---------------------------------------------------------------------------

/// Optional money-back / refund search parameters shared by singles and accas.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct MoneyBackScope {
    pub refund_amount: f64,
    pub retention_pct: f64,
    #[serde(default)]
    pub trigger_probability_pct: Option<f64>,
    #[serde(default)]
    pub sequential_only: bool,
}

impl MoneyBackScope {
    /// Validates bounds for money-back search parameters.
    pub fn validate(&self) -> Result<()> {
        if !self.refund_amount.is_finite()
            || self.refund_amount <= 0.0
            || self.refund_amount > MAX_REFUND
        {
            return Err(Error::bad("Enter a positive refund amount up to £10,000."));
        }
        if !valid_pct(self.retention_pct) {
            return Err(Error::bad("Enter a refund retention between 0% and 100%."));
        }
        if let Some(prob) = self.trigger_probability_pct
            && (!prob.is_finite() || prob <= 0.0 || prob > 100.0)
        {
            return Err(Error::bad(
                "Enter a refund trigger probability above 0% and up to 100%.",
            ));
        }
        Ok(())
    }

    /// Returns the effective trigger probability in `(0.0, 100.0]`, defaulting to 100%.
    pub fn trigger_pct(&self) -> f64 {
        self.trigger_probability_pct.unwrap_or(100.0)
    }

    /// Cash value of the refund in pounds (`refund_amount * retention_pct / 100`).
    pub fn refund_value(&self) -> f64 {
        round2(self.refund_amount * (self.retention_pct / 100.0))
    }
}

// ---------------------------------------------------------------------------
// 1. Standard Matched Betting Calculator (Qualifying / SNR / SR + Underlay / Overlay)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardKind {
    #[default]
    Qualifying,
    FreebetSnr,
    FreebetSr,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayMode {
    #[default]
    Standard,
    Underlay,
    Overlay,
    Custom,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StandardInput {
    pub back: f64,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
    #[serde(default)]
    pub kind: StandardKind,
    #[serde(default)]
    pub lay_mode: LayMode,
    #[serde(default)]
    pub custom_lay_stake: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LayOption {
    pub lay_stake: f64,
    pub liability: f64,
    pub cash: f64,
    pub win: f64,
    pub lose: f64,
    pub expected_pence: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct StandardResult {
    pub active: LayOption,
    pub standard: LayOption,
    pub underlay: LayOption,
    pub overlay: LayOption,
    pub rating_pct: f64,
}

fn evaluate_standard_lay(
    back: f64,
    lay: f64,
    stake: f64,
    rate: f64,
    kind: StandardKind,
    lay_stake: f64,
) -> LayOption {
    let cash_stake = if kind == StandardKind::Qualifying {
        stake
    } else {
        0.0
    };
    let back_win = if kind == StandardKind::FreebetSr {
        stake * back
    } else {
        stake * (back - 1.0)
    };
    let lay_stake = round2(lay_stake);
    let liability = lay_stake * (lay - 1.0);
    let win_p = pence(back_win - liability);
    let lose_p = pence(lay_stake * (1.0 - rate) - cash_stake);
    LayOption {
        lay_stake,
        liability: round2(liability),
        cash: round2(cash_stake + liability),
        win: pounds(win_p),
        lose: pounds(lose_p),
        expected_pence: win_p.min(lose_p),
    }
}

/// Computes standard, underlay, overlay, and optional custom lay outcomes.
pub fn calculate_standard(input: &StandardInput) -> Result<StandardResult> {
    if !valid_odds(input.back)
        || !valid_odds(input.lay)
        || !valid_stake(input.stake)
        || !valid_commission(input.commission)
    {
        return Err(Error::bad(
            "Enter decimal odds above 1, a positive stake and commission below 100%.",
        ));
    }
    let rate = input.commission / 100.0;
    let cash_stake = if input.kind == StandardKind::Qualifying {
        input.stake
    } else {
        0.0
    };
    let back_win = if input.kind == StandardKind::FreebetSr {
        input.stake * input.back
    } else {
        input.stake * (input.back - 1.0)
    };

    let standard_stake = (back_win + cash_stake) / (input.lay - rate);
    let (underlay_stake, overlay_stake) = match input.kind {
        StandardKind::Qualifying => {
            // Underlay: break even if bookmaker wins; Overlay: break even if exchange wins.
            let under = back_win / (input.lay - 1.0);
            let over = cash_stake / (1.0 - rate);
            (under, over)
        }
        StandardKind::FreebetSnr | StandardKind::FreebetSr => {
            // For free bets, underlay reduces lay by 15% (tilts profit to bookie), overlay increases by 15%.
            (standard_stake * 0.85, standard_stake * 1.15)
        }
    };

    let standard = evaluate_standard_lay(
        input.back,
        input.lay,
        input.stake,
        rate,
        input.kind,
        standard_stake,
    );
    let underlay = evaluate_standard_lay(
        input.back,
        input.lay,
        input.stake,
        rate,
        input.kind,
        underlay_stake,
    );
    let overlay = evaluate_standard_lay(
        input.back,
        input.lay,
        input.stake,
        rate,
        input.kind,
        overlay_stake,
    );

    let active = match input.lay_mode {
        LayMode::Standard => standard.clone(),
        LayMode::Underlay => underlay.clone(),
        LayMode::Overlay => overlay.clone(),
        LayMode::Custom => {
            let custom = input.custom_lay_stake.unwrap_or(standard.lay_stake);
            if !custom.is_finite() || custom < 0.0 || custom > MAX_ROLLOVER_AMOUNT {
                return Err(Error::bad("Enter a valid custom lay stake."));
            }
            evaluate_standard_lay(input.back, input.lay, input.stake, rate, input.kind, custom)
        }
    };

    let rating_pct = match input.kind {
        StandardKind::Qualifying => {
            round2_signed(100.0 + (pounds(standard.expected_pence) / input.stake) * 100.0)
        }
        StandardKind::FreebetSnr | StandardKind::FreebetSr => {
            round2_signed((pounds(standard.expected_pence) / input.stake) * 100.0)
        }
    };

    Ok(StandardResult {
        active,
        standard,
        underlay,
        overlay,
        rating_pct,
    })
}

// ---------------------------------------------------------------------------
// 2. Money Back / Risk-Free Calculator (also powers Singles Money Back Finder)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct MoneyBackInput {
    pub back: f64,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
    pub refund_amount: f64,
    pub retention_pct: f64,
    #[serde(default)]
    pub trigger_probability_pct: Option<f64>,
    #[serde(default)]
    pub underlay: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct MoneyBackResult {
    pub refund_amount: f64,
    pub retention_pct: f64,
    pub refund_value: f64,
    pub trigger_probability_pct: f64,
    pub lay_stake: f64,
    pub liability: f64,
    pub cash: f64,
    pub win: f64,
    pub lose_with_refund: f64,
    pub lose_no_refund: f64,
    pub expected_pence: i64,
    pub qualifying_loss_pence: i64,
    pub is_conditional: bool,
}

/// Computes Money Back / Risk-Free lay stake, liability, and outcomes.
///
/// When `trigger_probability_pct` is `None` or `100%` (unconditional "money back if bet loses"),
/// computes the exact equal-profit risk-free lay stake `(stake * back - refund_value) / (lay - rate)`.
/// When `trigger_probability_pct < 100%` (conditional refund such as "2nd to favourite" or "0-0 bore draw"),
/// computes the qualifying hedge plus expected value `qualifying_loss + trigger_prob * refund_value`.
pub fn calculate_money_back(input: &MoneyBackInput) -> Result<MoneyBackResult> {
    if !valid_odds(input.back)
        || !valid_odds(input.lay)
        || !valid_stake(input.stake)
        || !valid_commission(input.commission)
    {
        return Err(Error::bad(
            "Enter decimal odds above 1, a positive stake and commission below 100%.",
        ));
    }
    let scope = MoneyBackScope {
        refund_amount: input.refund_amount,
        retention_pct: input.retention_pct,
        trigger_probability_pct: input.trigger_probability_pct,
        sequential_only: false,
    };
    scope.validate()?;

    let rate = input.commission / 100.0;
    let trigger_pct = scope.trigger_pct();
    let is_conditional = trigger_pct < 99.999;
    let refund_value_exact = input.refund_amount * (input.retention_pct / 100.0);
    let refund_value = scope.refund_value();

    let back_win = input.stake * (input.back - 1.0);
    let raw_lay = if input.underlay {
        back_win / (input.lay - 1.0)
    } else if is_conditional {
        // Conditional refund: standard qualifying hedge keeps loss minimal if refund doesn't hit.
        (input.stake * input.back) / (input.lay - rate)
    } else {
        // Risk-free equal profit: profit_win == profit_lose_with_refund.
        ((input.stake * input.back - refund_value_exact) / (input.lay - rate)).max(0.0)
    };

    let lay_stake = round2(raw_lay);
    let liability = lay_stake * (input.lay - 1.0);
    let win_p = pence(back_win - liability);
    let lose_no_refund_p = pence(lay_stake * (1.0 - rate) - input.stake);
    let lose_with_refund_p = pence(lay_stake * (1.0 - rate) - input.stake + refund_value_exact);
    let qualifying_loss_pence = win_p.min(lose_no_refund_p);

    let expected_pence = if is_conditional {
        // Expected value = base qualifying outcome + probability of trigger * refund value.
        let trigger_bonus = (trigger_pct / 100.0) * refund_value_exact;
        pence(pounds(qualifying_loss_pence) + trigger_bonus)
    } else {
        win_p.min(lose_with_refund_p)
    };

    Ok(MoneyBackResult {
        refund_amount: round2(input.refund_amount),
        retention_pct: round2_signed(input.retention_pct),
        refund_value,
        trigger_probability_pct: round2_signed(trigger_pct),
        lay_stake,
        liability: round2(liability),
        cash: round2(input.stake + liability),
        win: pounds(win_p),
        lose_with_refund: pounds(lose_with_refund_p),
        lose_no_refund: pounds(lose_no_refund_p),
        expected_pence,
        qualifying_loss_pence,
        is_conditional,
    })
}

// ---------------------------------------------------------------------------
// 3. Acca Catcher / Acca Insurance Calculator (powers Accas Money Back Finder)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct AccaLegInput {
    #[serde(default)]
    pub label: Option<String>,
    pub back: f64,
    pub lay: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AccaCalcInput {
    pub stake: f64,
    pub commission: f64,
    #[serde(default)]
    pub refund_amount: f64,
    #[serde(default = "default_retention")]
    pub retention_pct: f64,
    pub legs: Vec<AccaLegInput>,
}

fn default_retention() -> f64 {
    75.0
}

#[derive(Clone, Debug, Serialize)]
pub struct AccaLegPlan {
    pub label: String,
    pub back: f64,
    pub lay: f64,
    pub lay_if_0_losses: f64,
    pub liability_if_0_losses: f64,
    pub lay_if_1_loss: f64,
    pub liability_if_1_loss: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AccaCalcResult {
    pub combined_back: f64,
    pub lay_product: f64,
    pub refund_amount: f64,
    pub retention_pct: f64,
    pub refund_value: f64,
    pub p_all_win_pct: f64,
    pub p_one_loss_pct: f64,
    pub no_lay_ev_pence: i64,
    pub lock_in_profit_pence: i64,
    pub standard_seq_profit_pence: i64,
    pub legs: Vec<AccaLegPlan>,
}

/// Evaluates an accumulator with optional 1-leg-loss Acca Insurance using exact
/// backwards induction (dynamic programming) for lock-in sequential lays plus no-lay EV.
pub fn calculate_acca(input: &AccaCalcInput) -> Result<AccaCalcResult> {
    if !valid_stake(input.stake) || !valid_commission(input.commission) {
        return Err(Error::bad(
            "Enter a positive stake up to £10,000 and commission below 100%.",
        ));
    }
    if !(MIN_LEGS..=MAX_LEGS).contains(&input.legs.len()) {
        return Err(Error::bad("Enter between 2 and 10 accumulator legs."));
    }
    if !input.refund_amount.is_finite()
        || input.refund_amount < 0.0
        || input.refund_amount > MAX_REFUND
    {
        return Err(Error::bad("Enter a refund amount between £0 and £10,000."));
    }
    if !valid_pct(input.retention_pct) {
        return Err(Error::bad("Enter a refund retention between 0% and 100%."));
    }
    for leg in &input.legs {
        if !valid_odds(leg.back) || !valid_odds(leg.lay) {
            return Err(Error::bad(
                "Enter decimal back and lay odds above 1 for every leg.",
            ));
        }
    }

    let n = input.legs.len();
    let rate = input.commission / 100.0;
    let refund_value_exact = input.refund_amount * (input.retention_pct / 100.0);
    let refund_value = round2(refund_value_exact);

    let mut combined_back = 1.0_f64;
    let mut lay_product = 1.0_f64;
    let mut p_all_win = 1.0_f64;
    for leg in &input.legs {
        combined_back *= leg.back;
        lay_product *= leg.lay;
        p_all_win *= 1.0 / leg.lay;
    }

    // Probability that exactly one leg loses (triggers Acca Insurance refund).
    let mut p_one_loss = 0.0_f64;
    for (idx, leg) in input.legs.iter().enumerate() {
        let p_lose_k = 1.0 - (1.0 / leg.lay);
        let mut p_others_win = 1.0_f64;
        for (j, other) in input.legs.iter().enumerate() {
            if j != idx {
                p_others_win *= 1.0 / other.lay;
            }
        }
        p_one_loss += p_lose_k * p_others_win;
    }

    let no_lay_ev =
        input.stake * combined_back * p_all_win + refund_value_exact * p_one_loss - input.stake;
    let no_lay_ev_pence = pence(no_lay_ev);

    // Exact backwards induction DP for Lock-In sequential lay with 1-leg-loss refund R.
    // v0[k] = equalized value before leg k with 0 losses so far.
    // v1[k] = equalized value before leg k with 1 loss so far.
    let mut v0 = vec![0.0_f64; n + 1];
    let mut v1 = vec![0.0_f64; n + 1];
    v0[n] = input.stake * combined_back;
    v1[n] = refund_value_exact;

    // Also compute standard sequential lay without insurance (R = 0) for comparison.
    let mut v0_no_refund = vec![0.0_f64; n + 1];
    v0_no_refund[n] = input.stake * combined_back;

    let mut lay0 = vec![0.0_f64; n];
    let mut lay1 = vec![0.0_f64; n];

    for k in (0..n).rev() {
        let lay_odds = input.legs[k].lay;
        let denom = lay_odds - rate;

        // With 1 loss already: win keeps v1[k+1], lose drops to 0.
        let s1 = (v1[k + 1] / denom).max(0.0);
        lay1[k] = s1;
        v1[k] = s1 * (1.0 - rate);

        // With 0 losses: win keeps v0[k+1], lose transitions to v1[k+1].
        let s0 = ((v0[k + 1] - v1[k + 1]) / denom).max(0.0);
        lay0[k] = s0;
        v0[k] = v1[k + 1] + s0 * (1.0 - rate);

        // Standard sequential without refund (R = 0).
        let s_plain = (v0_no_refund[k + 1] / denom).max(0.0);
        v0_no_refund[k] = s_plain * (1.0 - rate);
    }

    let lock_in_profit_pence = pence(v0[0] - input.stake);
    let standard_seq_profit_pence = pence(v0_no_refund[0] - input.stake);

    let legs = input
        .legs
        .iter()
        .enumerate()
        .map(|(idx, leg)| {
            let l0 = round2(lay0[idx]);
            let l1 = round2(lay1[idx]);
            AccaLegPlan {
                label: clean_label(leg.label.as_deref(), format!("Leg {}", idx + 1)),
                back: leg.back,
                lay: leg.lay,
                lay_if_0_losses: l0,
                liability_if_0_losses: round2(l0 * (leg.lay - 1.0)),
                lay_if_1_loss: l1,
                liability_if_1_loss: round2(l1 * (leg.lay - 1.0)),
            }
        })
        .collect();

    Ok(AccaCalcResult {
        combined_back: (combined_back * 10_000.0).round() / 10_000.0,
        lay_product: (lay_product * 10_000.0).round() / 10_000.0,
        refund_amount: round2(input.refund_amount),
        retention_pct: round2_signed(input.retention_pct),
        refund_value,
        p_all_win_pct: round2_signed(p_all_win * 100.0),
        p_one_loss_pct: round2_signed(p_one_loss * 100.0),
        no_lay_ev_pence,
        lock_in_profit_pence,
        standard_seq_profit_pence,
        legs,
    })
}

/// Fast-path lock-in profit and no-lay EV evaluator for the acca search inner loop.
/// Avoids heap allocations while ranking thousands of candidate combinations.
pub(crate) fn score_acca_money_back(
    back_lay_pairs: &[(f64, f64)],
    stake: f64,
    commission: f64,
    refund_value_exact: f64,
) -> (i64, i64) {
    let n = back_lay_pairs.len();
    let rate = commission / 100.0;
    let mut combined_back = 1.0_f64;
    let mut p_all_win = 1.0_f64;
    for &(b, l) in back_lay_pairs {
        combined_back *= b;
        p_all_win *= 1.0 / l;
    }
    let mut p_one_loss = 0.0_f64;
    for (idx, &(_, l_k)) in back_lay_pairs.iter().enumerate() {
        let p_lose_k = 1.0 - (1.0 / l_k);
        let mut p_others = 1.0_f64;
        for (j, &(_, l_j)) in back_lay_pairs.iter().enumerate() {
            if j != idx {
                p_others *= 1.0 / l_j;
            }
        }
        p_one_loss += p_lose_k * p_others;
    }
    let no_lay_ev_pence =
        pence(stake * combined_back * p_all_win + refund_value_exact * p_one_loss - stake);

    let mut v0 = stake * combined_back;
    let mut v1 = refund_value_exact;
    for idx in (0..n).rev() {
        let (_, lay_odds) = back_lay_pairs[idx];
        let denom = lay_odds - rate;
        let next_v1 = (v1 / denom).max(0.0) * (1.0 - rate);
        let s0 = ((v0 - v1) / denom).max(0.0);
        let next_v0 = v1 + s0 * (1.0 - rate);
        v0 = next_v0;
        v1 = next_v1;
    }
    let lock_in_pence = pence(v0 - stake);
    (lock_in_pence, no_lay_ev_pence)
}

// ---------------------------------------------------------------------------
// 4. Early Payout (2UP / EP) Calculator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct EarlyPayoutInput {
    pub back: f64,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
    pub cashout_back_odds: f64,
    #[serde(default)]
    pub cashout_commission: Option<f64>,
    #[serde(default)]
    pub custom_lay_stake: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EarlyPayoutResult {
    pub init_lay_stake: f64,
    pub init_liability: f64,
    pub qualifying_loss: f64,
    pub full_turnaround_profit: f64,
    pub cashout_back_stake: f64,
    pub locked_profit_win: f64,
    pub locked_profit_comeback: f64,
    pub guaranteed_locked_profit: f64,
}

/// Computes initial qualifying hedge, full-turnaround jackpot, and 2UP cash-out back stake.
pub fn calculate_early_payout(input: &EarlyPayoutInput) -> Result<EarlyPayoutResult> {
    let cashout_comm = input.cashout_commission.unwrap_or(input.commission);
    if !valid_odds(input.back)
        || !valid_odds(input.lay)
        || !valid_odds(input.cashout_back_odds)
        || !valid_stake(input.stake)
        || !valid_commission(input.commission)
        || !valid_commission(cashout_comm)
    {
        return Err(Error::bad(
            "Enter decimal odds above 1, a positive stake and commission below 100%.",
        ));
    }
    let rate = input.commission / 100.0;
    let rate2 = cashout_comm / 100.0;

    let init_lay_stake = match input.custom_lay_stake {
        Some(custom) => {
            if !custom.is_finite() || custom <= 0.0 || custom > MAX_ROLLOVER_AMOUNT {
                return Err(Error::bad("Enter a valid initial lay stake."));
            }
            round2(custom)
        }
        None => round2((input.stake * input.back) / (input.lay - rate)),
    };
    let init_liability = init_lay_stake * (input.lay - 1.0);
    let bookie_profit = input.stake * (input.back - 1.0);
    let ql_win_p = pence(bookie_profit - init_liability);
    let ql_lose_p = pence(init_lay_stake * (1.0 - rate) - input.stake);
    let qualifying_loss_p = ql_win_p.min(ql_lose_p);

    // Once bookie pays out early (2UP), bookie profit is already banked.
    let full_turnaround_p = pence(bookie_profit + init_lay_stake * (1.0 - rate));

    // Optimal exchange back stake to lock in equal profit across win vs comeback.
    let denom = 1.0 + (input.cashout_back_odds - 1.0) * (1.0 - rate2);
    let cashout_back_stake = round2((init_lay_stake * (input.lay - rate)) / denom);

    let locked_win_p = pence(
        bookie_profit - init_liability
            + cashout_back_stake * (input.cashout_back_odds - 1.0) * (1.0 - rate2),
    );
    let locked_comeback_p =
        pence(bookie_profit + init_lay_stake * (1.0 - rate) - cashout_back_stake);

    Ok(EarlyPayoutResult {
        init_lay_stake,
        init_liability: round2(init_liability),
        qualifying_loss: pounds(qualifying_loss_p),
        full_turnaround_profit: pounds(full_turnaround_p),
        cashout_back_stake,
        locked_profit_win: pounds(locked_win_p),
        locked_profit_comeback: pounds(locked_comeback_p),
        guaranteed_locked_profit: pounds(locked_win_p.min(locked_comeback_p)),
    })
}

// ---------------------------------------------------------------------------
// 5. Each Way (EW) / Extra Place Calculator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct EachWayInput {
    pub stake: f64,
    pub win_back: f64,
    pub place_fraction_den: f64,
    pub win_lay: f64,
    pub place_lay: f64,
    pub commission: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct EachWayResult {
    pub place_back: f64,
    pub total_stake: f64,
    pub win_lay_stake: f64,
    pub win_liability: f64,
    pub place_lay_stake: f64,
    pub place_liability: f64,
    pub total_liability: f64,
    pub profit_win: f64,
    pub profit_place: f64,
    pub profit_lose: f64,
    pub qualifying_loss: f64,
    pub profit_extra_place: f64,
    pub implied_odds: f64,
}

/// Computes Each Way win/place lay stakes, qualifying cost, and Extra Place jackpot profit.
pub fn calculate_each_way(input: &EachWayInput) -> Result<EachWayResult> {
    if !valid_stake(input.stake)
        || !valid_odds(input.win_back)
        || !valid_odds(input.win_lay)
        || !valid_odds(input.place_lay)
        || !valid_commission(input.commission)
        || !input.place_fraction_den.is_finite()
        || input.place_fraction_den < 1.0
        || input.place_fraction_den > 20.0
    {
        return Err(Error::bad(
            "Enter valid Each Way odds, stake, place fraction (e.g. 4 or 5) and commission.",
        ));
    }

    let rate = input.commission / 100.0;
    let place_back = 1.0 + (input.win_back - 1.0) / input.place_fraction_den;

    let win_lay_stake = round2((input.stake * input.win_back) / (input.win_lay - rate));
    let win_liability = win_lay_stake * (input.win_lay - 1.0);
    let place_lay_stake = round2((input.stake * place_back) / (input.place_lay - rate));
    let place_liability = place_lay_stake * (input.place_lay - 1.0);

    let win_back_net = input.stake * (input.win_back - 1.0) - win_liability;
    let win_lay_net = win_lay_stake * (1.0 - rate) - input.stake;
    let place_back_net = input.stake * (place_back - 1.0) - place_liability;
    let place_lay_net = place_lay_stake * (1.0 - rate) - input.stake;

    // Outcomes:
    // 1. Horse wins: win back wins + place back wins.
    let profit_win_p = pence(win_back_net + place_back_net);
    // 2. Horse places (within exchange places): win lay wins + place back wins.
    let profit_place_p = pence(win_lay_net + place_back_net);
    // 3. Horse loses completely: win lay wins + place lay wins.
    let profit_lose_p = pence(win_lay_net + place_lay_net);
    // 4. Horse finishes in the Extra Place: bookie pays place, BOTH exchange lays win!
    let profit_extra_place_p =
        pence(win_lay_net + input.stake * (place_back - 1.0) + place_lay_stake * (1.0 - rate));

    let ql_p = profit_win_p.min(profit_place_p).min(profit_lose_p);
    let implied_odds = if ql_p < 0 {
        round2_signed(profit_extra_place_p as f64 / (-ql_p) as f64)
    } else {
        0.0
    };

    Ok(EachWayResult {
        place_back: (place_back * 1000.0).round() / 1000.0,
        total_stake: round2(input.stake * 2.0),
        win_lay_stake,
        win_liability: round2(win_liability),
        place_lay_stake,
        place_liability: round2(place_liability),
        total_liability: round2(win_liability + place_liability),
        profit_win: pounds(profit_win_p),
        profit_place: pounds(profit_place_p),
        profit_lose: pounds(profit_lose_p),
        qualifying_loss: pounds(ql_p),
        profit_extra_place: pounds(profit_extra_place_p),
        implied_odds,
    })
}

// ---------------------------------------------------------------------------
// 6. Dutching Calculator (2-6 outcomes, Total Stake or Fix First / Free Bet SNR)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DutchMode {
    #[default]
    TotalStake,
    FirstStake,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DutchOutcomeInput {
    #[serde(default)]
    pub label: Option<String>,
    pub odds: f64,
    #[serde(default)]
    pub commission: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DutchingInput {
    pub stake: f64,
    #[serde(default)]
    pub mode: DutchMode,
    #[serde(default)]
    pub first_is_freebet_snr: bool,
    pub outcomes: Vec<DutchOutcomeInput>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DutchOutcomeResult {
    pub label: String,
    pub odds: f64,
    pub commission: f64,
    pub stake: f64,
    pub return_amount: f64,
    pub profit: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DutchingResult {
    pub total_cash_outlay: f64,
    pub guaranteed_profit: f64,
    pub overround_pct: f64,
    pub outcomes: Vec<DutchOutcomeResult>,
}

/// Computes equal-profit dutching stakes across 2-6 outcomes (including SNR free-bet dutching).
pub fn calculate_dutching(input: &DutchingInput) -> Result<DutchingResult> {
    if !valid_stake(input.stake) {
        return Err(Error::bad("Enter a positive stake up to £10,000."));
    }
    if !(MIN_DUTCH_OUTCOMES..=MAX_DUTCH_OUTCOMES).contains(&input.outcomes.len()) {
        return Err(Error::bad("Enter between 2 and 6 outcomes to dutch."));
    }
    for outcome in &input.outcomes {
        if !valid_odds(outcome.odds) || !valid_commission(outcome.commission) {
            return Err(Error::bad(
                "Enter decimal odds above 1 and commission below 100% for every outcome.",
            ));
        }
    }

    let eff: Vec<f64> = input
        .outcomes
        .iter()
        .map(|o| 1.0 + (o.odds - 1.0) * (1.0 - o.commission / 100.0))
        .collect();
    let overround_pct = round2_signed(
        input
            .outcomes
            .iter()
            .map(|o| 100.0 / o.odds)
            .sum::<f64>(),
    );

    let stakes: Vec<f64> = if input.first_is_freebet_snr || input.mode == DutchMode::FirstStake {
        let first_return = if input.first_is_freebet_snr {
            let comm0 = input.outcomes[0].commission / 100.0;
            input.stake * (input.outcomes[0].odds - 1.0) * (1.0 - comm0)
        } else {
            input.stake * eff[0]
        };
        eff.iter()
            .enumerate()
            .map(|(idx, &multiplier)| {
                if idx == 0 {
                    round2(input.stake)
                } else {
                    round2(first_return / multiplier)
                }
            })
            .collect()
    } else {
        let inv_sum: f64 = eff.iter().map(|&m| 1.0 / m).sum();
        let target_return = input.stake / inv_sum;
        eff.iter().map(|&m| round2(target_return / m)).collect()
    };

    let total_cash_outlay: f64 = stakes
        .iter()
        .enumerate()
        .map(|(idx, &s)| {
            if idx == 0 && input.first_is_freebet_snr {
                0.0
            } else {
                s
            }
        })
        .sum();
    let total_cash_outlay = round2(total_cash_outlay);

    let mut min_profit_p = i64::MAX;
    let outcomes: Vec<DutchOutcomeResult> = input
        .outcomes
        .iter()
        .enumerate()
        .map(|(idx, o)| {
            let s = stakes[idx];
            let ret = if idx == 0 && input.first_is_freebet_snr {
                s * (o.odds - 1.0) * (1.0 - o.commission / 100.0)
            } else {
                s * eff[idx]
            };
            let profit_p = pence(ret - total_cash_outlay);
            if profit_p < min_profit_p {
                min_profit_p = profit_p;
            }
            DutchOutcomeResult {
                label: clean_label(o.label.as_deref(), format!("Outcome {}", idx + 1)),
                odds: o.odds,
                commission: o.commission,
                stake: s,
                return_amount: round2(ret),
                profit: pounds(profit_p),
            }
        })
        .collect();

    Ok(DutchingResult {
        total_cash_outlay,
        guaranteed_profit: pounds(if min_profit_p == i64::MAX {
            0
        } else {
            min_profit_p
        }),
        overround_pct,
        outcomes,
    })
}

// ---------------------------------------------------------------------------
// 7. Partial Lay (Unmatched Bet) Calculator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct PartialLayInput {
    pub back: f64,
    pub stake: f64,
    pub matched_lay_stake: f64,
    pub matched_lay_odds: f64,
    pub new_lay_odds: f64,
    pub commission: f64,
    #[serde(default)]
    pub kind: StandardKind,
}

#[derive(Clone, Debug, Serialize)]
pub struct PartialLayResult {
    pub remaining_lay_stake: f64,
    pub remaining_liability: f64,
    pub matched_liability: f64,
    pub total_liability: f64,
    pub win: f64,
    pub lose: f64,
    pub expected_pence: i64,
}

/// Computes the exact remaining lay stake at `new_lay_odds` after a partial lay match.
pub fn calculate_partial_lay(input: &PartialLayInput) -> Result<PartialLayResult> {
    if !valid_odds(input.back)
        || !valid_odds(input.matched_lay_odds)
        || !valid_odds(input.new_lay_odds)
        || !valid_stake(input.stake)
        || !input.matched_lay_stake.is_finite()
        || input.matched_lay_stake < 0.0
        || input.matched_lay_stake > MAX_ROLLOVER_AMOUNT
        || !valid_commission(input.commission)
    {
        return Err(Error::bad(
            "Enter valid odds, stake, already-matched lay stake, and commission.",
        ));
    }

    let rate = input.commission / 100.0;
    let cash_stake = if input.kind == StandardKind::Qualifying {
        input.stake
    } else {
        0.0
    };
    let back_win = if input.kind == StandardKind::FreebetSr {
        input.stake * input.back
    } else {
        input.stake * (input.back - 1.0)
    };

    let matched_liability = input.matched_lay_stake * (input.matched_lay_odds - 1.0);
    let win_so_far = back_win - matched_liability;
    let lose_so_far = input.matched_lay_stake * (1.0 - rate) - cash_stake;

    let remaining_lay_stake =
        round2(((win_so_far - lose_so_far) / (input.new_lay_odds - rate)).max(0.0));
    let remaining_liability = remaining_lay_stake * (input.new_lay_odds - 1.0);

    let win_p = pence(win_so_far - remaining_liability);
    let lose_p = pence(lose_so_far + remaining_lay_stake * (1.0 - rate));

    Ok(PartialLayResult {
        remaining_lay_stake,
        remaining_liability: round2(remaining_liability),
        matched_liability: round2(matched_liability),
        total_liability: round2(matched_liability + remaining_liability),
        win: pounds(win_p),
        lose: pounds(lose_p),
        expected_pence: win_p.min(lose_p),
    })
}

// ---------------------------------------------------------------------------
// 8. Rule 4 Calculator (Horse Racing Non-Runner Deductions)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct Rule4Input {
    pub back: f64,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
    pub deduction_p: f64,
    #[serde(default)]
    pub kind: StandardKind,
    #[serde(default)]
    pub existing_lay_stake: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Rule4Result {
    pub adjusted_back: f64,
    pub deduction_p: f64,
    pub recommended_lay_stake: f64,
    pub recommended_liability: f64,
    pub win: f64,
    pub lose: f64,
    pub expected_pence: i64,
    pub existing_win: Option<f64>,
    pub existing_lose: Option<f64>,
}

/// Computes Rule 4 adjusted back odds and updated matched-betting lay figures.
pub fn calculate_rule4(input: &Rule4Input) -> Result<Rule4Result> {
    if !valid_odds(input.back)
        || !valid_odds(input.lay)
        || !valid_stake(input.stake)
        || !valid_commission(input.commission)
        || !input.deduction_p.is_finite()
        || !(0.0..=90.0).contains(&input.deduction_p)
    {
        return Err(Error::bad(
            "Enter valid odds, stake, commission and Rule 4 deduction (0p to 90p).",
        ));
    }

    let factor = 1.0 - (input.deduction_p / 100.0);
    let adjusted_back = 1.0 + (input.back - 1.0) * factor;
    if !valid_odds(adjusted_back) {
        return Err(Error::bad("Adjusted back odds must remain above 1.0."));
    }

    let rate = input.commission / 100.0;
    let cash_stake = if input.kind == StandardKind::Qualifying {
        input.stake
    } else {
        0.0
    };
    let back_win = if input.kind == StandardKind::FreebetSr {
        input.stake * adjusted_back
    } else {
        input.stake * (adjusted_back - 1.0)
    };

    let rec = evaluate_standard_lay(
        adjusted_back,
        input.lay,
        input.stake,
        rate,
        input.kind,
        (back_win + cash_stake) / (input.lay - rate),
    );

    let (existing_win, existing_lose) = match input.existing_lay_stake {
        Some(existing) if (0.0..=MAX_ROLLOVER_AMOUNT).contains(&existing) => {
            let ex = evaluate_standard_lay(
                adjusted_back,
                input.lay,
                input.stake,
                rate,
                input.kind,
                existing,
            );
            (Some(ex.win), Some(ex.lose))
        }
        Some(_) => return Err(Error::bad("Enter a valid existing lay stake.")),
        None => (None, None),
    };

    Ok(Rule4Result {
        adjusted_back: (adjusted_back * 1000.0).round() / 1000.0,
        deduction_p: round2_signed(input.deduction_p),
        recommended_lay_stake: rec.lay_stake,
        recommended_liability: rec.liability,
        win: rec.win,
        lose: rec.lose,
        expected_pence: rec.expected_pence,
        existing_win,
        existing_lose,
    })
}

// ---------------------------------------------------------------------------
// 9. Odds Boost / Price Boost Calculator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct OddsBoostInput {
    pub boosted_back: f64,
    #[serde(default)]
    pub normal_back: Option<f64>,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct OddsBoostResult {
    pub equal_profit: LayOption,
    pub profit_on_bookie: LayOption,
    pub profit_on_exchange: LayOption,
    pub extra_profit_vs_normal: Option<f64>,
}

/// Computes Equal Profit, Profit-on-Bookie, and Profit-on-Exchange hedges for a price boost.
pub fn calculate_odds_boost(input: &OddsBoostInput) -> Result<OddsBoostResult> {
    if !valid_odds(input.boosted_back)
        || !valid_odds(input.lay)
        || !valid_stake(input.stake)
        || !valid_commission(input.commission)
    {
        return Err(Error::bad(
            "Enter boosted back odds, lay odds, a positive stake and commission below 100%.",
        ));
    }
    if let Some(normal) = input.normal_back
        && !valid_odds(normal)
    {
        return Err(Error::bad("Enter normal back odds above 1.0 or leave blank."));
    }

    let rate = input.commission / 100.0;
    let equal_stake = (input.stake * input.boosted_back) / (input.lay - rate);
    // Break even on exchange win -> all arb profit lands if bookie wins.
    let bookie_stake = input.stake / (1.0 - rate);
    // Break even on bookie win -> all arb profit lands if exchange lay wins.
    let exchange_stake = (input.stake * (input.boosted_back - 1.0)) / (input.lay - 1.0);

    let equal_profit = evaluate_standard_lay(
        input.boosted_back,
        input.lay,
        input.stake,
        rate,
        StandardKind::Qualifying,
        equal_stake,
    );
    let profit_on_bookie = evaluate_standard_lay(
        input.boosted_back,
        input.lay,
        input.stake,
        rate,
        StandardKind::Qualifying,
        bookie_stake,
    );
    let profit_on_exchange = evaluate_standard_lay(
        input.boosted_back,
        input.lay,
        input.stake,
        rate,
        StandardKind::Qualifying,
        exchange_stake,
    );

    let extra_profit_vs_normal = input.normal_back.map(|normal| {
        let normal_lay = (input.stake * normal) / (input.lay - rate);
        let normal_opt = evaluate_standard_lay(
            normal,
            input.lay,
            input.stake,
            rate,
            StandardKind::Qualifying,
            normal_lay,
        );
        pounds(equal_profit.expected_pence.saturating_sub(normal_opt.expected_pence))
    });

    Ok(OddsBoostResult {
        equal_profit,
        profit_on_bookie,
        profit_on_exchange,
        extra_profit_vs_normal,
    })
}

// ---------------------------------------------------------------------------
// 10. Bonus Rollover / Wagering EV Calculator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct RolloverInput {
    pub deposit: f64,
    pub bonus: f64,
    pub wagering_multiplier: f64,
    #[serde(default)]
    pub applies_to_deposit_and_bonus: bool,
    pub qualifying_loss_pct: f64,
    #[serde(default = "default_rollover_odds")]
    pub avg_odds: f64,
}

fn default_rollover_odds() -> f64 {
    3.0
}

#[derive(Clone, Debug, Serialize)]
pub struct RolloverResult {
    pub total_wagering: f64,
    pub full_rollover_cost: f64,
    pub conservative_ev: f64,
    pub bustout_expected_turnover: f64,
    pub bustout_ev: f64,
    pub breakeven_loss_pct: f64,
    pub positive_ev: bool,
}

/// Computes wagering turnover, conservative EV, bust-out EV, and break-even loss % for bonuses.
pub fn calculate_rollover(input: &RolloverInput) -> Result<RolloverResult> {
    if !input.deposit.is_finite()
        || input.deposit < 0.0
        || input.deposit > MAX_ROLLOVER_AMOUNT
        || !input.bonus.is_finite()
        || input.bonus <= 0.0
        || input.bonus > MAX_ROLLOVER_AMOUNT
        || !input.wagering_multiplier.is_finite()
        || input.wagering_multiplier <= 0.0
        || input.wagering_multiplier > MAX_WAGERING_MULTIPLIER
        || !valid_pct(input.qualifying_loss_pct)
        || !valid_odds(input.avg_odds)
    {
        return Err(Error::bad(
            "Enter valid deposit, bonus, wagering multiplier, loss % and average odds.",
        ));
    }

    let base = if input.applies_to_deposit_and_bonus {
        input.deposit + input.bonus
    } else {
        input.bonus
    };
    let total_wagering = base * input.wagering_multiplier;
    let loss_rate = input.qualifying_loss_pct / 100.0;
    let full_rollover_cost = total_wagering * loss_rate;
    let conservative_ev_p = pence(input.bonus - full_rollover_cost);

    // If betting at avg_odds, probability of busting out at the bookie reduces expected wagering.
    let bankroll = (input.deposit + input.bonus).max(input.bonus);
    let bustout_expected_turnover = total_wagering.min(bankroll * input.avg_odds);
    let bustout_cost = bustout_expected_turnover * loss_rate;
    let bustout_ev_p = pence(input.bonus - bustout_cost);

    let breakeven_loss_pct = if total_wagering > 0.0 {
        round2_signed((input.bonus / total_wagering) * 100.0)
    } else {
        0.0
    };

    Ok(RolloverResult {
        total_wagering: round2(total_wagering),
        full_rollover_cost: round2(full_rollover_cost),
        conservative_ev: pounds(conservative_ev_p),
        bustout_expected_turnover: round2(bustout_expected_turnover),
        bustout_ev: pounds(bustout_ev_p),
        breakeven_loss_pct,
        positive_ev: bustout_ev_p > 0,
    })
}

// ---------------------------------------------------------------------------
// Unified HTTP API Dispatcher: POST /api/calculators
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(tag = "calculator", rename_all = "snake_case")]
pub enum CalculatorRequest {
    Standard(StandardInput),
    MoneyBack(MoneyBackInput),
    Acca(AccaCalcInput),
    EarlyPayout(EarlyPayoutInput),
    EachWay(EachWayInput),
    Dutching(DutchingInput),
    PartialLay(PartialLayInput),
    Rule4(Rule4Input),
    OddsBoost(OddsBoostInput),
    Rollover(RolloverInput),
}

#[derive(Debug, Serialize)]
#[serde(tag = "calculator", rename_all = "snake_case")]
pub enum CalculatorResponse {
    Standard(StandardResult),
    MoneyBack(MoneyBackResult),
    Acca(AccaCalcResult),
    EarlyPayout(EarlyPayoutResult),
    EachWay(EachWayResult),
    Dutching(DutchingResult),
    PartialLay(PartialLayResult),
    Rule4(Rule4Result),
    OddsBoost(OddsBoostResult),
    Rollover(RolloverResult),
}

/// Dispatches a typed calculator request to its validated integer-pence implementation.
pub fn evaluate(req: CalculatorRequest) -> Result<CalculatorResponse> {
    match req {
        CalculatorRequest::Standard(input) => {
            Ok(CalculatorResponse::Standard(calculate_standard(&input)?))
        }
        CalculatorRequest::MoneyBack(input) => {
            Ok(CalculatorResponse::MoneyBack(calculate_money_back(&input)?))
        }
        CalculatorRequest::Acca(input) => Ok(CalculatorResponse::Acca(calculate_acca(&input)?)),
        CalculatorRequest::EarlyPayout(input) => Ok(CalculatorResponse::EarlyPayout(
            calculate_early_payout(&input)?,
        )),
        CalculatorRequest::EachWay(input) => {
            Ok(CalculatorResponse::EachWay(calculate_each_way(&input)?))
        }
        CalculatorRequest::Dutching(input) => {
            Ok(CalculatorResponse::Dutching(calculate_dutching(&input)?))
        }
        CalculatorRequest::PartialLay(input) => {
            Ok(CalculatorResponse::PartialLay(calculate_partial_lay(&input)?))
        }
        CalculatorRequest::Rule4(input) => Ok(CalculatorResponse::Rule4(calculate_rule4(&input)?)),
        CalculatorRequest::OddsBoost(input) => {
            Ok(CalculatorResponse::OddsBoost(calculate_odds_boost(&input)?))
        }
        CalculatorRequest::Rollover(input) => {
            Ok(CalculatorResponse::Rollover(calculate_rollover(&input)?))
        }
    }
}

/// HTTP handler for `POST /api/calculators`.
pub async fn run(Json(req): Json<CalculatorRequest>) -> Result<Json<CalculatorResponse>> {
    Ok(Json(evaluate(req)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_underlay_and_overlay_break_even_on_respective_sides() {
        let res = calculate_standard(&StandardInput {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            kind: StandardKind::Qualifying,
            lay_mode: LayMode::Underlay,
            custom_lay_stake: None,
        })
        .unwrap();
        assert_eq!(res.standard.lay_stake, 9.74);
        assert_eq!(res.underlay.lay_stake, 9.52);
        // Underlay breaks even (within 1p rounding) when bookie wins.
        assert!(res.underlay.win.abs() <= 0.02);
        // Overlay breaks even (within 1p rounding) when exchange wins.
        assert_eq!(res.overlay.lay_stake, 10.20);
        assert!(res.overlay.lose.abs() <= 0.02);
    }

    #[test]
    fn money_back_risk_free_equalizes_profit_and_beats_qualifying() {
        // £10 risk-free bet refunded as £10 free bet @ 75% retention (£7.50 value), Back 5.0 / Lay 5.1 @ 2%.
        let res = calculate_money_back(&MoneyBackInput {
            back: 5.0,
            lay: 5.1,
            stake: 10.0,
            commission: 2.0,
            refund_amount: 10.0,
            retention_pct: 75.0,
            trigger_probability_pct: None,
            underlay: false,
        })
        .unwrap();
        // (10 * 5 - 7.5) / (5.1 - 0.02) = 42.5 / 5.08 = 8.366 -> 8.37
        assert_eq!(res.lay_stake, 8.37);
        assert_eq!(res.refund_value, 7.5);
        assert!(!res.is_conditional);
        assert!(res.expected_pence > 550); // ~£5.68 guaranteed profit
        assert!((res.win - res.lose_with_refund).abs() <= 0.05);
    }

    #[test]
    fn money_back_conditional_computes_expected_value() {
        let res = calculate_money_back(&MoneyBackInput {
            back: 3.0,
            lay: 3.05,
            stake: 10.0,
            commission: 2.0,
            refund_amount: 10.0,
            retention_pct: 75.0,
            trigger_probability_pct: Some(25.0),
            underlay: false,
        })
        .unwrap();
        assert!(res.is_conditional);
        // Qualifying loss ~ -£0.36, plus 25% of £7.50 (+£1.875) => positive EV around +£1.51.
        assert!(res.qualifying_loss_pence < 0);
        assert!(res.expected_pence > 140 && res.expected_pence < 165);
    }

    #[test]
    fn acca_insurance_lock_in_matches_dp_and_fast_scorer() {
        let input = AccaCalcInput {
            stake: 10.0,
            commission: 2.0,
            refund_amount: 10.0,
            retention_pct: 75.0,
            legs: vec![
                AccaLegInput { label: Some("A".into()), back: 1.5, lay: 1.52 },
                AccaLegInput { label: Some("B".into()), back: 1.6, lay: 1.62 },
                AccaLegInput { label: Some("C".into()), back: 1.7, lay: 1.73 },
                AccaLegInput { label: Some("D".into()), back: 1.8, lay: 1.84 },
            ],
        };
        let res = calculate_acca(&input).unwrap();
        assert!(res.lock_in_profit_pence > 0);
        assert!(res.no_lay_ev_pence > 0);
        assert!(res.standard_seq_profit_pence < 0);
        assert_eq!(res.legs.len(), 4);
        assert!(res.legs[0].lay_if_0_losses > 0.0);

        let pairs: Vec<(f64, f64)> = input.legs.iter().map(|l| (l.back, l.lay)).collect();
        let (fast_lock, fast_ev) = score_acca_money_back(&pairs, 10.0, 2.0, 7.5);
        assert_eq!(fast_lock, res.lock_in_profit_pence);
        assert_eq!(fast_ev, res.no_lay_ev_pence);
    }

    #[test]
    fn early_payout_2up_locks_in_guaranteed_profit() {
        let res = calculate_early_payout(&EarlyPayoutInput {
            back: 3.0,
            lay: 3.05,
            stake: 20.0,
            commission: 2.0,
            cashout_back_odds: 1.2,
            cashout_commission: Some(2.0),
            custom_lay_stake: None,
        })
        .unwrap();
        assert!(res.qualifying_loss < 0.0);
        assert!(res.full_turnaround_profit > 50.0);
        assert!(res.cashout_back_stake > 40.0);
        assert!(res.guaranteed_locked_profit > 8.0);
        assert!((res.locked_profit_win - res.locked_profit_comeback).abs() <= 0.05);
    }

    #[test]
    fn each_way_extra_place_calculates_both_lays_and_jackpot() {
        let res = calculate_each_way(&EachWayInput {
            stake: 10.0,
            win_back: 11.0,
            place_fraction_den: 5.0,
            win_lay: 11.5,
            place_lay: 3.1,
            commission: 2.0,
        })
        .unwrap();
        assert_eq!(res.place_back, 3.0);
        assert_eq!(res.total_stake, 20.0);
        assert!(res.win_lay_stake > 9.0);
        assert!(res.place_lay_stake > 9.0);
        // Extra place pays place back (+20) + place lay (+~9.55) + win lay net (~-0.6) => ~£29!
        assert!(res.profit_extra_place > 25.0);
        assert!(res.implied_odds > 10.0);
    }

    #[test]
    fn dutching_supports_total_stake_and_snr_free_bet() {
        let total = calculate_dutching(&DutchingInput {
            stake: 100.0,
            mode: DutchMode::TotalStake,
            first_is_freebet_snr: false,
            outcomes: vec![
                DutchOutcomeInput { label: Some("Home".into()), odds: 2.1, commission: 0.0 },
                DutchOutcomeInput { label: Some("Away".into()), odds: 2.1, commission: 0.0 },
            ],
        })
        .unwrap();
        assert_eq!(total.outcomes[0].stake, 50.0);
        assert_eq!(total.outcomes[1].stake, 50.0);
        assert_eq!(total.guaranteed_profit, 5.0);

        let snr = calculate_dutching(&DutchingInput {
            stake: 10.0,
            mode: DutchMode::FirstStake,
            first_is_freebet_snr: true,
            outcomes: vec![
                DutchOutcomeInput { label: Some("Home".into()), odds: 4.0, commission: 0.0 },
                DutchOutcomeInput { label: Some("Not Home".into()), odds: 1.33, commission: 0.0 },
            ],
        })
        .unwrap();
        assert_eq!(snr.outcomes[0].stake, 10.0);
        // Return on FB = 30. Stake on Not Home = 30 / 1.33 = 22.56 -> profit ~ £7.44!
        assert!((snr.guaranteed_profit - 7.44).abs() <= 0.02);
    }

    #[test]
    fn partial_lay_rule4_odds_boost_and_rollover_produce_valid_results() {
        let partial = calculate_partial_lay(&PartialLayInput {
            back: 3.0,
            stake: 10.0,
            matched_lay_stake: 5.0,
            matched_lay_odds: 3.1,
            new_lay_odds: 3.2,
            commission: 2.0,
            kind: StandardKind::Qualifying,
        })
        .unwrap();
        assert!(partial.remaining_lay_stake > 4.0 && partial.remaining_lay_stake < 5.0);
        assert!((partial.win - partial.lose).abs() <= 0.05);

        let r4 = calculate_rule4(&Rule4Input {
            back: 5.0,
            lay: 4.3,
            stake: 10.0,
            commission: 2.0,
            deduction_p: 20.0,
            kind: StandardKind::Qualifying,
            existing_lay_stake: Some(9.8),
        })
        .unwrap();
        // 1 + (5 - 1) * 0.8 = 4.2
        assert_eq!(r4.adjusted_back, 4.2);
        assert!(r4.existing_win.is_some());

        let boost = calculate_odds_boost(&OddsBoostInput {
            boosted_back: 4.0,
            normal_back: 3.0.into(),
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
        })
        .unwrap();
        assert!(boost.equal_profit.expected_pence > 250);
        assert!(boost.extra_profit_vs_normal.unwrap() > 3.0);

        let roll = calculate_rollover(&RolloverInput {
            deposit: 50.0,
            bonus: 50.0,
            wagering_multiplier: 5.0,
            applies_to_deposit_and_bonus: false,
            qualifying_loss_pct: 4.0,
            avg_odds: 3.0,
        })
        .unwrap();
        assert_eq!(roll.total_wagering, 250.0);
        assert_eq!(roll.full_rollover_cost, 10.0);
        assert_eq!(roll.conservative_ev, 40.0);
        assert_eq!(roll.breakeven_loss_pct, 20.0);
        assert!(roll.positive_ev);
    }

    #[test]
    fn rejects_invalid_calculator_inputs() {
        assert!(calculate_standard(&StandardInput {
            back: 1.0,
            lay: 2.0,
            stake: 10.0,
            commission: 2.0,
            kind: StandardKind::Qualifying,
            lay_mode: LayMode::Standard,
            custom_lay_stake: None,
        })
        .is_err());
        assert!(calculate_money_back(&MoneyBackInput {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            refund_amount: 0.0,
            retention_pct: 75.0,
            trigger_probability_pct: None,
            underlay: false,
        })
        .is_err());
        assert!(calculate_acca(&AccaCalcInput {
            stake: 10.0,
            commission: 2.0,
            refund_amount: 10.0,
            retention_pct: 75.0,
            legs: vec![AccaLegInput { label: None, back: 2.0, lay: 2.1 }],
        })
        .is_err());
    }

    #[test]
    fn json_dispatcher_deserializes_all_ten_calculators_without_tag_collision() {
        let payloads = [
            serde_json::json!({
                "calculator": "standard", "back": 3.0, "lay": 3.1, "stake": 10.0,
                "commission": 2.0, "kind": "freebet_snr", "lay_mode": "underlay"
            }),
            serde_json::json!({
                "calculator": "money_back", "back": 5.0, "lay": 5.1, "stake": 10.0,
                "commission": 2.0, "refund_amount": 10.0, "retention_pct": 75.0
            }),
            serde_json::json!({
                "calculator": "acca", "stake": 10.0, "commission": 2.0,
                "refund_amount": 10.0, "retention_pct": 75.0,
                "legs": [{"back": 1.5, "lay": 1.52}, {"back": 1.6, "lay": 1.62}]
            }),
            serde_json::json!({
                "calculator": "early_payout", "back": 3.0, "lay": 3.05, "stake": 10.0,
                "commission": 2.0, "cashout_back_odds": 1.2
            }),
            serde_json::json!({
                "calculator": "each_way", "stake": 10.0, "win_back": 11.0,
                "place_fraction_den": 5.0, "win_lay": 11.5, "place_lay": 3.1, "commission": 2.0
            }),
            serde_json::json!({
                "calculator": "dutching", "stake": 20.0, "mode": "total_stake",
                "outcomes": [{"odds": 2.1}, {"odds": 2.05}]
            }),
            serde_json::json!({
                "calculator": "partial_lay", "back": 3.0, "stake": 10.0,
                "matched_lay_stake": 4.0, "matched_lay_odds": 3.1, "new_lay_odds": 3.2,
                "commission": 2.0, "kind": "qualifying"
            }),
            serde_json::json!({
                "calculator": "rule4", "back": 5.0, "lay": 4.2, "stake": 10.0,
                "commission": 2.0, "deduction_p": 20.0, "kind": "qualifying"
            }),
            serde_json::json!({
                "calculator": "odds_boost", "boosted_back": 4.0, "normal_back": 3.0,
                "lay": 3.1, "stake": 10.0, "commission": 2.0
            }),
            serde_json::json!({
                "calculator": "rollover", "deposit": 50.0, "bonus": 50.0,
                "wagering_multiplier": 5.0, "qualifying_loss_pct": 4.0
            }),
        ];
        for payload in payloads {
            let req: CalculatorRequest = serde_json::from_value(payload).unwrap();
            let resp = evaluate(req).unwrap();
            let serialized = serde_json::to_value(resp).unwrap();
            assert!(serialized.get("calculator").is_some());
        }
    }
}
