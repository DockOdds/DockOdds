use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::{
    calculator::{Calculation, Prices, pence},
    football::league_name,
    server::{Error, Result},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Filters {
    pub min_back: Option<f64>,
    pub max_back: Option<f64>,
    pub max_liability: Option<f64>,
    pub min_liquidity: Option<f64>,
}

impl Filters {
    pub fn validate(self) -> Result<()> {
        if [self.min_back, self.max_back]
            .into_iter()
            .flatten()
            .any(|value| !(1.01..=10_000.0).contains(&value))
            || self
                .min_back
                .zip(self.max_back)
                .is_some_and(|(min, max)| min > max)
        {
            return Err(Error::bad("Enter a valid decimal back-odds range."));
        }
        if [self.max_liability, self.min_liquidity]
            .into_iter()
            .flatten()
            .any(|value| !(0.01..=10_000_000.0).contains(&value))
        {
            return Err(Error::bad(
                "Enter a positive liability or liquidity limit up to £10,000,000.",
            ));
        }
        Ok(())
    }

    pub fn allows_prices(self, prices: Prices, result: &Calculation) -> bool {
        self.min_back.is_none_or(|min| prices.back >= min)
            && self.max_back.is_none_or(|max| prices.back <= max)
            && self
                .max_liability
                .is_none_or(|max| pence(result.liability) <= pence(max))
    }

    pub fn required_size(self, result: &Calculation) -> f64 {
        result.lay_stake.max(self.min_liquidity.unwrap_or_default())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Plan {
    pub league: Option<String>,
    pub due: Option<NaiveDate>,
    pub offer_id: Option<String>,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default)]
    pub free_stake_returned: bool,
}

impl Plan {
    pub fn validate(&self) -> Result<()> {
        if self
            .league
            .as_deref()
            .is_some_and(|id| league_name(id).is_none())
        {
            return Err(Error::bad("Choose a supported football league."));
        }
        self.filters.validate()
    }
}
