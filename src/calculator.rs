use axum::Json;
use serde::{Deserialize, Serialize};

use crate::{
    server::{Error, Result},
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
    (value * 100.0 + 0.5).floor() as i64
}

pub fn calculate(prices: Prices) -> Result<Calculation> {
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
    let lay_stake = pence((back_win + cash_stake) / (lay - rate)) as f64 / 100.0;
    let liability = lay_stake * (lay - 1.0);
    let win = back_win - liability;
    let lose = lay_stake * (1.0 - rate) - cash_stake;
    Ok(Calculation {
        lay_stake,
        liability,
        cash: cash_stake + liability,
        win,
        lose,
        expected_pence: pence(win.min(lose)),
    })
}

fn valid_odds(value: f64) -> bool {
    value > 1.0 && value <= 10_000.0
}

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
}
