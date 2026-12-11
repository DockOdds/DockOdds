use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};

use crate::{
    server::{Error, Result, Shared},
    settings::valid_stake,
};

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

pub fn pence(value: f64) -> i64 {
    let scaled = value.abs() * 100.0;
    // Allow for binary floating-point drift at a half-penny boundary.
    let adjusted = scaled + scaled.max(1.0) * f64::EPSILON;
    adjusted.round().copysign(value) as i64
}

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

pub(crate) fn previous_expected_pence(prices: Prices) -> Result<i64> {
    let hedge = hedge(prices)?;
    Ok((hedge.win.min(hedge.lose) * 100.0 + 0.5).floor() as i64)
}

struct Hedge {
    lay_stake: f64,
    liability: f64,
    cash: f64,
    win: f64,
    lose: f64,
}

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

fn valid_odds(value: f64) -> bool {
    value > 1.0 && value <= 10_000.0
}

#[derive(Deserialize, Default)]
pub struct RunQuery {
    #[serde(default)]
    pub preview: Option<String>,
}

impl RunQuery {
    fn is_preview(&self) -> bool {
        self.preview
            .as_deref()
            .is_some_and(|value| matches!(value, "1" | "true"))
    }
}

pub async fn run(
    State(app): State<Shared>,
    Query(query): Query<RunQuery>,
    Json(prices): Json<Prices>,
) -> Result<Json<Calculation>> {
    let result = calculate(prices)?;
    if !query.is_preview() {
        crate::calculations::record(&app.store.open()?, prices, &result)?;
    }
    Ok(Json(result))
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
