//! ============================================================================
//! Module:      crate::calculator
//! Purpose:     Matched-betting lay stake, liability, and profit-strategy maths.
//! Details:     Computes qualifying and free-bet (SNR/SR) hedge figures with
//!              deterministic integer-pence rounding and explicit bounds checks.
//! ============================================================================

use axum::Json;
use serde::{Deserialize, Serialize};

use crate::{
    server::{Error, Result},
    settings::valid_stake,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfitStrategy {
    #[default]
    Lesser,
    Greater,
    FiftyFifty,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Qualifying,
    Freebet,
    Manual,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Prices {
    pub back: f64,
    pub lay: f64,
    pub stake: f64,
    pub commission: f64,
    pub mode: Mode,
    #[serde(default)]
    pub stake_returned: bool,
}

#[derive(Debug, Serialize)]
pub struct Calculation {
    pub lay_stake: f64,
    pub liability: f64,
    pub cash: f64,
    pub win: f64,
    pub lose: f64,
    pub expected_pence: i64,
}

/// Maximum decimal odds accepted by the matched-betting calculator.
const MAX_DECIMAL_ODDS: f64 = 10_000.0;

/// Converts a pound amount in floating-point to signed integer pence.
///
/// Parameters:
/// - `value`: Finite pound amount (bounded by validated stake and odds limits).
///
/// Returns:
/// - Nearest whole pence value (`i64`), compensating for binary float drift at `.5p`.
pub fn pence(value: f64) -> i64 {
    let scaled = value.abs() * 100.0;
    // Allow for binary floating-point drift at a half-penny boundary.
    let adjusted = scaled + scaled.max(1.0) * f64::EPSILON;
    // MISRA-DEVIATION(DOCK-04): caller inputs are finite and bounded well within i64 range.
    adjusted.round().copysign(value) as i64
}

/// Selects the auto-logged profit in pence according to the configured strategy.
///
/// Parameters:
/// - `win`: Back-bet-wins outcome in pence.
/// - `lose`: Lay-bet-wins outcome in pence.
/// - `strategy`: Configured strategy (`Lesser`, `Greater`, or `FiftyFifty`).
///
/// Returns:
/// - Chosen outcome in signed integer pence.
pub fn profit_pence(win: i64, lose: i64, strategy: ProfitStrategy) -> i64 {
    match strategy {
        ProfitStrategy::Lesser => win.min(lose),
        ProfitStrategy::Greater => win.max(lose),
        ProfitStrategy::FiftyFifty => pence((win as f64 + lose as f64) / 200.0),
    }
}

impl Calculation {
    /// Evaluates the configured profit strategy against this calculation's outcomes.
    pub fn profit_for(&self, strategy: ProfitStrategy) -> i64 {
        profit_pence(pence(self.win), pence(self.lose), strategy)
    }
}

/// Computes lay stake, liability, required cash, and rounded back/lay outcomes.
///
/// Parameters:
/// - `prices`: Validated decimal odds, stake, commission, and bet mode.
///
/// Returns:
/// - `Ok(Calculation)` on valid inputs, or HTTP 400 `Error` if bounds fail.
pub fn calculate(prices: Prices) -> Result<Calculation> {
    let hedge = hedge(prices)?;
    let win = pence(hedge.win);
    let lose = pence(hedge.lose);
    Ok(Calculation {
        lay_stake: hedge.lay_stake,
        liability: hedge.liability,
        cash: hedge.cash,
        win: win as f64 / 100.0,
        lose: lose as f64 / 100.0,
        expected_pence: win.min(lose),
    })
}

/// Computes the legacy floor-rounded expected pence used only for open-bet repair migration.
pub(crate) fn previous_expected_pence(prices: Prices) -> Result<i64> {
    let hedge = hedge(prices)?;
    // MISRA-DEVIATION(DOCK-04): hedge outcomes are finite and bounded well within i64 range.
    Ok((hedge.win.min(hedge.lose) * 100.0 + 0.5).floor() as i64)
}

struct Hedge {
    lay_stake: f64,
    liability: f64,
    cash: f64,
    win: f64,
    lose: f64,
}

/// Validates calculator inputs and computes raw unrounded hedge figures.
fn hedge(prices: Prices) -> Result<Hedge> {
    let Prices {
        back,
        lay,
        stake,
        commission,
        mode,
        stake_returned,
    } = prices;
    if mode == Mode::Manual
        || !valid_odds(back)
        || !valid_odds(lay)
        || !valid_stake(stake)
        || !(0.0..100.0).contains(&commission)
    {
        return Err(Error::bad(
            "Enter decimal odds above 1, a positive stake and commission below 100%.",
        ));
    }
    let rate = commission / 100.0;
    let cash_stake = if mode == Mode::Qualifying { stake } else { 0.0 };
    let back_win = if mode == Mode::Freebet && stake_returned {
        stake * back
    } else {
        stake * (back - 1.0)
    };
    let unrounded_stake = (back_win + cash_stake) / (lay - rate);
    let lay_stake = (unrounded_stake * 100.0 + 0.5).floor() / 100.0;
    let liability = lay_stake * (lay - 1.0);
    Ok(Hedge {
        lay_stake,
        liability,
        cash: cash_stake + liability,
        win: back_win - liability,
        lose: lay_stake * (1.0 - rate) - cash_stake,
    })
}

/// Checks that decimal odds lie strictly above 1.0 and within `MAX_DECIMAL_ODDS`.
fn valid_odds(value: f64) -> bool {
    value > 1.0 && value <= MAX_DECIMAL_ODDS
}

/// HTTP handler for `POST /api/calculate`.
pub async fn run(Json(prices): Json<Prices>) -> Result<Json<Calculation>> {
    Ok(Json(calculate(prices)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_qualifying_and_free_bet_outcomes() {
        let mut prices = Prices {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        };
        let result = calculate(prices).unwrap();
        assert_eq!(result.lay_stake, 9.74);
        assert_eq!(result.expected_pence, -45);

        prices.mode = Mode::Freebet;
        assert_eq!(calculate(prices).unwrap().lay_stake, 6.49);
        prices.stake_returned = true;
        assert_eq!(calculate(prices).unwrap().lay_stake, 9.74);
    }

    #[test]
    fn logs_the_lower_displayed_outcome_at_a_half_penny_loss() {
        let result = calculate(Prices {
            stake: 1.0,
            back: 1.01,
            lay: 3.5,
            commission: 0.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        })
        .unwrap();
        assert_eq!(result.win, -0.72);
        assert_eq!(result.lose, -0.71);
        assert_eq!(result.expected_pence, -72);
        assert_eq!(pence(-1.005), -101);
        assert_eq!(pence(1.005), 101);
    }

    #[test]
    fn computes_profit_for_lesser_greater_and_fifty_fifty_strategies() {
        assert_eq!(profit_pence(720, 724, ProfitStrategy::Lesser), 720);
        assert_eq!(profit_pence(720, 724, ProfitStrategy::Greater), 724);
        assert_eq!(profit_pence(720, 724, ProfitStrategy::FiftyFifty), 722);

        assert_eq!(profit_pence(-72, -71, ProfitStrategy::Lesser), -72);
        assert_eq!(profit_pence(-72, -71, ProfitStrategy::Greater), -71);
        assert_eq!(profit_pence(-72, -71, ProfitStrategy::FiftyFifty), -72);

        assert_eq!(profit_pence(720, 721, ProfitStrategy::FiftyFifty), 721);
        assert_eq!(profit_pence(-44, -40, ProfitStrategy::FiftyFifty), -42);
    }

    #[test]
    fn rejects_invalid_calculator_inputs() {
        let base = Prices {
            back: 2.5,
            lay: 2.6,
            stake: 10.0,
            commission: 2.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        };
        let invalid = [
            Prices { mode: Mode::Manual, ..base },
            Prices { back: 1.0, ..base },
            Prices { back: 10_000.5, ..base },
            Prices { lay: 0.9, ..base },
            Prices { lay: f64::NAN, ..base },
            Prices { stake: 0.0, ..base },
            Prices { stake: -5.0, ..base },
            Prices { stake: 10_001.0, ..base },
            Prices { commission: -0.1, ..base },
            Prices { commission: 100.0, ..base },
        ];
        for prices in invalid {
            assert!(calculate(prices).is_err(), "expected error for {prices:?}");
        }
    }

    #[test]
    fn separates_cash_needed_for_qualifying_and_free_bets() {
        let qualifying = calculate(Prices {
            back: 4.0,
            lay: 4.1,
            stake: 20.0,
            commission: 0.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        })
        .unwrap();
        assert!((qualifying.cash - (20.0 + qualifying.liability)).abs() < 1e-9);

        let freebet = calculate(Prices {
            back: 4.0,
            lay: 4.1,
            stake: 20.0,
            commission: 0.0,
            mode: Mode::Freebet,
            stake_returned: false,
        })
        .unwrap();
        assert!((freebet.cash - freebet.liability).abs() < 1e-9);
        assert!(freebet.expected_pence > 0);
    }
}
